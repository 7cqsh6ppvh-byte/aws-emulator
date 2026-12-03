Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 4836bace9e60d2f000801e243508981d1ee22eb8

# A MultiAvailabilityZone policy is stored and reported with PolicyLanguage STANDARD, and a SIMPLIFIED configuration is read as a default policy, because the crate quotes only half of PolicyDetails$PolicyLanguage's sentence

_Filed: 2026-12-03T23:44:17Z_
_Operation: GetLifecyclePolicy | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `4836bace9e60d2f000801e243508981d1ee22eb8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate treats the `PolicyLanguage` member as a two-valued statement of ONE fact — "default policy" vs "custom policy" — and derives it from the record's `default_policy` flag alone. The model in this repo gives `SIMPLIFIED` to TWO kinds of policy: "SIMPLIFIED To create a default or MultiAvailabilityZone policy". The crate's constant, its read projection and its test all quote that bullet with the second kind cut off ("`SIMPLIFIED` To create a default policy"), so a MultiAvailabilityZone policy — which the model separately says is NOT a default policy (`LifecyclePolicy$DefaultPolicy`: "false - the policy is a custom policy or a MultiAvailabilityZone policy") — cannot be expressed at all. Two observable consequences of the one conflation:

1. READ (this operation). A MultiAvailabilityZone policy created the only way the crate accepts one (`PolicyClass: MULTI_AVAILABILITY_ZONE_POLICY` with a custom `PolicyDetails` and no `PolicyLanguage`) is stored with `PolicyLanguage = STANDARD` (`materialized_policy_details`, src/state.rs:624) and every read reports `STANDARD` (`policy_language()` → `effective_policy_details`, src/state.rs:868, 992-998) — the value the model documents for "a custom policy", not the value it documents for a MultiAvailabilityZone policy. A caller that then feeds that reported configuration back with the documented language, `SIMPLIFIED`, is refused: `immutable_member_changed` compares the stated language against `policy_language()` and answers "The following parameter(s) cannot be updated: PolicyLanguage" (src/state.rs:1870-1876).

2. WRITE. A create that states the documented language for the class — `PolicyClass: MULTI_AVAILABILITY_ZONE_POLICY` plus `PolicyDetails.PolicyLanguage: SIMPLIFIED` — is read as a request for a DEFAULT policy (`is_default`, src/ops/create_lifecycle_policy.rs:219-220, via `policy_language_is_simplified`, :604-608). The request is then refused for the very members a MultiAvailabilityZone snapshot policy is configured from (`custom_policy_only_violation` refuses `PolicyDetails.ResourceTypes`, `PolicyDetails.TargetTags`, `PolicyDetails.Schedules` for a default policy, src/state.rs:2070-2079), or, if those are omitted, is stored with `default_policy = true` beside `policy_class = MULTI_AVAILABILITY_ZONE_POLICY`.

This is NOT the already-open hybrid issue (20261201T183728Z-dlm-createlifecyclepolicy-wrong-behavior--r5): that one is about a request that states the `DefaultPolicy` member TOGETHER with `PolicyClass`, and about the cross-Region copy members such a record then holds. The defect here is the `PolicyLanguage` member's own sentence being read as naming one kind of policy instead of two, which is why a MultiAvailabilityZone policy's reported language is wrong even for a record that carries no `DefaultPolicy` at all and would survive a fix that merely stops a record being both a default and a MultiAvailabilityZone policy. It is also not the "[... only] admission table" issue (20261202T034721Z-...-r6), which is about `Exclusions.ExcludeTags` and `CopyTags`, not about the language member.

## Evidence

MODEL — `smithy_query(query="doc", shape="PolicyDetails", member="PolicyLanguage")`:
  "The type of policy to create. Specify one of the following: SIMPLIFIED To create a default or MultiAvailabilityZone policy. STANDARD To create a custom policy."

MODEL — `smithy_query(query="shape", shape="LifecyclePolicy")`, member `DefaultPolicy`:
  "Indicates whether the policy is a default lifecycle policy or a custom lifecycle policy. true - the policy is a default policy. false - the policy is a custom policy or a MultiAvailabilityZone policy."

MODEL — `smithy_query(query="doc", shape="CreateLifecyclePolicyRequest", member="PolicyClass")`:
  "MULTI_AVAILABILITY_ZONE_POLICY - Creates a MultiAvailabilityZone policy that takes a snapshot of each Multi-AZ volume every 15 minutes ... MultiAvailabilityZone policies create EBS snapshots only."

CODE — the stale quotation the whole equation rests on, services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:151-154:
```
/// The `PolicyLanguage` value that marks a policy as a DEFAULT policy:
/// `PolicyDetails$PolicyLanguage` documents `SIMPLIFIED` as "To create a default
/// policy" and `STANDARD` as "To create a custom policy".
pub const SIMPLIFIED_POLICY_LANGUAGE: &str = "SIMPLIFIED";
```

CODE — the read this operation serves, src/state.rs:992-998 (reached from src/ops/get_lifecycle_policy.rs:154 `policy.to_policy()` → src/state.rs:1118 `effective_policy_details()` → src/state.rs:868 `details.policy_language = Some(self.policy_language().to_string());`):
```
    pub fn policy_language(&self) -> &'static str {
        if self.default_policy {
            SIMPLIFIED_POLICY_LANGUAGE
        } else {
            STANDARD_POLICY_LANGUAGE
        }
    }
```
with its own doc one line above (src/state.rs:983-987): "`PolicyDetails$PolicyLanguage` documents `SIMPLIFIED` as \"To create a default policy\" and `STANDARD` as \"To create a custom policy\", so the language is the wire name of the one flag the record keeps for it" — a policy of the MultiAvailabilityZone class is neither flag value the model admits for it.

CODE — what is stamped onto the stored configuration, src/state.rs:620 and :624:
```
        details.policy_language = Some(SIMPLIFIED_POLICY_LANGUAGE.to_string());
...
    details.policy_language = Some(STANDARD_POLICY_LANGUAGE.to_string());
```
(the first for `PolicyKind::Default`, the second for `PolicyKind::Custom` — the only two kinds `materialized_policy_details` knows.)

CODE — the create reading `SIMPLIFIED` as "this is a default policy", src/ops/create_lifecycle_policy.rs:216-220 and :602-608:
```
        // A default policy is one created either by naming `DefaultPolicy`, or by
        // a `PolicyDetails` whose `PolicyLanguage` is `SIMPLIFIED` ("To create a
        // default policy"); everything else is a custom policy.
        let is_default = input.default_policy.is_some()
            || policy_language_is_simplified(input.policy_details.as_ref());
...
/// True when `details` declares the `SIMPLIFIED` policy language, which
/// `PolicyDetails$PolicyLanguage` documents as "To create a default policy".
fn policy_language_is_simplified(details: Option<&PolicyDetails>) -> bool {
```

CODE — the refusal a SIMPLIFIED MultiAvailabilityZone create then hits, src/state.rs:2070-2079:
```
pub fn custom_policy_only_violation(
    default_policy: bool,
    details: Option<&PolicyDetails>,
) -> Option<InvalidRequestException> {
    if !default_policy {
        return None;
    }
    let refused = custom_policy_only_parameters_in_policy_details(details);
    (!refused.is_empty()).then(|| custom_policy_only_parameters_refused(&refused))
```
(the member list at src/state.rs:2035-2042 includes `ResourceTypes`, `TargetTags`, `Schedules`.)

CODE — the update refusing the documented language back, src/state.rs:1870-1876:
```
    if details
        .policy_language
        .as_deref()
        .is_some_and(|stated| stated != policy.policy_language())
    {
        return Some(POLICY_LANGUAGE_MEMBER);
    }
```

TEST COVERAGE — the behaviour is pinned only for the two kinds the stale quote names, and the stated reason repeats the misquote; no case in the crate covers a policy of the MultiAvailabilityZone class. tests/all/policy_language_immutability.rs:6-14:
```
//! The rule under test: the kind of policy a record is — a DEFAULT policy or a
//! CUSTOM one, which `PolicyDetails$PolicyLanguage` names ("`SIMPLIFIED` To
//! create a default policy", "`STANDARD` To create a custom policy") — is decided
//! when the policy is created and an update cannot change it
```
and tests/all/policy_language_immutability.rs:43-54:
```
/// Every `PolicyLanguageValues` member, from
/// `smithy_query(query="shape", shape="PolicyLanguageValues")`: the kind of
/// policy each one names is `PolicyDetails$PolicyLanguage`'s documentation —
/// `SIMPLIFIED` "To create a default policy", `STANDARD` "To create a custom
/// policy".
const POLICY_LANGUAGE_VALUES: &[&str] = &["SIMPLIFIED", "STANDARD"];

/// The language a DEFAULT policy's configuration names.
const DEFAULT_POLICY_LANGUAGE: &str = "SIMPLIFIED";

/// The language a CUSTOM policy's configuration names.
const CUSTOM_POLICY_LANGUAGE: &str = "STANDARD";
```
The only test that exercises the class, tests/all/policy_class.rs, never states `PolicyLanguage` at all (grep for `PolicyLanguage` / `SIMPLIFIED` in that file: no matches).

## Steps to Reproduce

1. POST /policies signed for us-east-1 with {"ExecutionRoleArn": "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole", "Description": "maz policy", "State": "ENABLED", "PolicyClass": "MULTI_AVAILABILITY_ZONE_POLICY", "PolicyDetails": {"PolicyType": "EBS_SNAPSHOT_MANAGEMENT", "ResourceTypes": ["VOLUME"], "TargetTags": [{"Key": "tier", "Value": "prod"}], "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"}, "RetainRule": {"Count": 1}}]}} and observe HTTP 200 with a PolicyId
2. GET /policies/{PolicyId} and observe Policy.PolicyClass = "MULTI_AVAILABILITY_ZONE_POLICY" reported beside Policy.PolicyDetails.PolicyLanguage = "STANDARD" — the value PolicyDetails$PolicyLanguage documents for "a custom policy", while the same member documents SIMPLIFIED "To create a default or MultiAvailabilityZone policy"
3. PATCH /policies/{PolicyId} with the configuration that read reported, with the documented language added: {"PolicyDetails": {"PolicyLanguage": "SIMPLIFIED", "PolicyType": "EBS_SNAPSHOT_MANAGEMENT", "ResourceTypes": ["VOLUME"], "TargetTags": [{"Key": "tier", "Value": "prod"}], "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"}, "RetainRule": {"Count": 1}}]}} and observe 400 InvalidRequestException "The following parameter(s) cannot be updated: PolicyLanguage" (src/state.rs:1870-1876 + :1487-1492)
4. POST /policies with the same body as step 1 but with "PolicyLanguage": "SIMPLIFIED" inside PolicyDetails — the language the model documents for a MultiAvailabilityZone policy — and observe 400 InvalidRequestException "The parameters PolicyDetails.ResourceTypes, PolicyDetails.TargetTags, PolicyDetails.Schedules are supported for custom policies only.", because src/ops/create_lifecycle_policy.rs:219-220 read SIMPLIFIED as a request for a DEFAULT policy
5. POST /policies with {"ExecutionRoleArn": "...", "Description": "maz policy", "State": "ENABLED", "PolicyClass": "MULTI_AVAILABILITY_ZONE_POLICY", "PolicyDetails": {"PolicyLanguage": "SIMPLIFIED", "ResourceType": "VOLUME"}} and observe HTTP 200, then GET /policies/{PolicyId} and observe Policy.DefaultPolicy = true for a policy of the MultiAvailabilityZone class, which LifecyclePolicy$DefaultPolicy documents as reported false
