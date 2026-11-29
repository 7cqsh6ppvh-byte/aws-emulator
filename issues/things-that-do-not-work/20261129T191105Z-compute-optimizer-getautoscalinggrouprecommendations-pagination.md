Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: aac429aa1f785e48f53d540a18cc437e9038b5c9

# Page-token fingerprint digests the RAW autoScalingGroupArns list instead of the selection it names, so two spellings of one selection mint non-interchangeable tokens

_Filed: 2026-11-29T19:11:04Z_
_Operation: GetAutoScalingGroupRecommendations | Class: pagination_

> _Note: this issue was identified against the code base at commit `aac429aa1f785e48f53d540a18cc437e9038b5c9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetAutoScalingGroupRecommendations binds the raw `autoScalingGroupArns` list into its page-token selection fingerprint, although the selection it actually applies is membership in that list: a repeated entry, and an entry naming a group of another Region (which can never equal `group.arn_in(&region)` and so selects nothing), both leave the reported sequence identical while changing the digest. A `nextToken` minted by one spelling is then refused with 400 InvalidParameterValueException / INVALID_NEXT_TOKEN_MESSAGE when the walk is resumed with the other, which is exactly the outcome the handler's own comment above the fingerprint says cannot happen ("so two spellings of one selection mint interchangeable tokens") and exactly what `crate::state::selected_list`'s doc says the fingerprint exists to prevent.

Three sibling readers of this crate have the same cause and the same symptom, while two others get it right:

* GetRDSDatabaseRecommendations digests `&resource_arns` (the raw clone) and selects by `resource_arns.contains(&resource.arn_in(&region))`.
* GetIdleRecommendations digests `&resource_arns` and selects by `resource_arns.contains(arn)`.
* GetLicenseRecommendations is the clearest case: it builds the NORMALISED selection `requested_arns: BTreeSet<&str>` and then digests the raw `resource_arns` Vec anyway.
* GetEBSVolumeRecommendations and GetLambdaFunctionRecommendations digest the RESOLVED selection (`requested_volumes` / `requested_functions`), so the same request shapes do resume there.

(The identical defect on GetEC2InstanceRecommendations is already filed separately; that issue names EBS and Lambda as the readers that do it right and does not cover these four.)

## Evidence

The raw list is what is digested — `src/ops/get_auto_scaling_group_recommendations.rs:243`:
```
        let requested_arns: Vec<String> = input.auto_scaling_group_arns.clone().unwrap_or_default();
```
and `src/ops/get_auto_scaling_group_recommendations.rs:290-300`, the comment and the fingerprint it describes:
```
        // ... Every
        // member goes in as the SELECTION it names rather than as it arrived — `filters`
        // through [`crate::state::selected_list`], the value this handler reads the member
        // through — so two spellings of one selection mint interchangeable tokens.
        let selection_fingerprint = crate::state::fingerprint(&(
            Self::NAME,
            &account_id,
            &requested_arns,
            crate::state::selected_list(input.filters.as_deref()),
            &requested_architectures,
        ));
```
The selection is mere membership, so a duplicate or another Region's ARN changes nothing about it — `src/ops/get_auto_scaling_group_recommendations.rs:354-359`:
```
        let for_account: Vec<(&crate::state::AnalyzedAutoScalingGroup, String)> = analyses
            .iter()
            .filter(|group| group.account_id == account_id)
            .map(|group| (group, group.arn_in(&region)))
            .filter(|(_, arn)| requested_arns.is_empty() || requested_arns.contains(arn))
```
The crate states the rule the fingerprint exists for — `src/state.rs:2271-2282`:
```
/// An optional list member as the SELECTION it names, which is what a reader digests into
/// [`fingerprint`] rather than the member as it arrived off the wire.
/// ... so the two spellings have to
/// digest to ONE fingerprint. Digesting the raw `Option` instead renders them differently,
/// and a token one spelling minted is then refused when the walk is resumed with the other
/// instead of resuming the same sequence.
```
and the digest is of the Debug rendering (`src/state.rs:2267-2269`: `::hex::encode(Sha256::digest(format!("{value:?}").as_bytes()))`), so `[A]` and `[A, A]` digest differently.

The same cause in the siblings: `src/ops/get_rds_database_recommendations.rs:238` (`let resource_arns = input.resource_arns.clone().unwrap_or_default();`) digested at `:290-297`, selected at `:365`; `src/ops/get_idle_recommendations.rs:222` digested at `:281-288`, selected at `:379-383`; and `src/ops/get_license_recommendations.rs:250-256` digests `&resource_arns` while `:319-320` builds the normalised selection it actually uses:
```
        let requested_arns: ::std::collections::BTreeSet<&str> =
            resource_arns.iter().map(String::as_str).collect();
```
used at `:332`: `requested_arns.is_empty() || requested_arns.contains(resource_arn.as_str())`.

The readers that do it right: `src/ops/get_ebs_volume_recommendations.rs:205-223` digests `&requested_volumes` (the resolved ids) and `src/ops/get_lambda_function_recommendations.rs:208-226` digests `&requested_functions`.

Test coverage: `tests/all/shared_paging_rules.rs:731-737` and `:750-796` cross only the absent-vs-empty spellings (`list_member("GetAutoScalingGroupRecommendations", "autoScalingGroupArns")`, forms `null` and `[]`), which `unwrap_or_default()` already maps to one value; no test exercises a repeated or other-Region entry, so nothing pins the current behaviour.

## Steps to Reproduce

1. Start the emulator, call UpdateEnrollmentStatus(status=Active) and let the analysis become due, so GetAutoScalingGroupRecommendations reports at least two Auto Scaling groups.
2. Call GetAutoScalingGroupRecommendations with {"autoScalingGroupArns": [arnA, arnB], "maxResults": 1} for two analysed group ARNs of this Region; keep the returned nextToken.
3. Call it again with {"autoScalingGroupArns": [arnA, arnB, arnA], "maxResults": 1, "nextToken": <that token>} — the duplicate entry selects exactly the same two groups.
4. Expected (the handler's own comment, and what GetEBSVolumeRecommendations does for the same shape): the token resumes the walk and the second page is returned.
5. Actual: 400 InvalidParameterValueException with the crate's invalid-nextToken message, because the fingerprint digested the raw list.
6. Repeat with a third entry that is a group ARN of another Region (which the selection can never match) — the token is refused the same way.
7. Repeat steps 2-5 against GetRDSDatabaseRecommendations, GetIdleRecommendations and GetLicenseRecommendations with their `resourceArns` member for the same refusal.
