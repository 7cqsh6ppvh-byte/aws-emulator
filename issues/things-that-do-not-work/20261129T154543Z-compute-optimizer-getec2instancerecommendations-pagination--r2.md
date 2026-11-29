Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 7cdbf3ddc5b389b579b7858abbf5e0ce35118416

# Page-token fingerprint digests the RAW instanceArns list instead of the selection it resolves to, so two spellings of one selection mint non-interchangeable tokens

_Filed: 2026-11-29T15:45:43Z_
_Operation: GetEC2InstanceRecommendations | Class: pagination_

> _Note: this issue was identified against the code base at commit `7cdbf3ddc5b389b579b7858abbf5e0ce35118416`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetEC2InstanceRecommendations resolves `instanceArns` into the selection it actually applies — `requested_instance_ids`, which drops every ARN of another Region and is the value the per-instance filter is run against — but binds the RAW `instanceArns` list into the page-token selection fingerprint instead. Two requests whose resolved selection is identical therefore mint tokens neither can resume: `{"instanceArns": [A]}` versus `{"instanceArns": [A, A]}` (the same ARN twice), and `{"instanceArns": [A]}` versus `{"instanceArns": [A, B]}` where B is an instance ARN of a different Region (which the handler skips, so it selects nothing). Both pairs report the identical sequence, yet a `nextToken` minted by one is refused with 400 InvalidParameterValueException / INVALID_NEXT_TOKEN_MESSAGE when the walk is resumed with the other.

This contradicts (a) the handler's own comment above the fingerprint, which states that every member goes in as the SELECTION it names rather than as it arrived, and (b) the two sibling boundary-paged readers of the same crate, which digest the RESOLVED identifier selection (`requested_volumes` / `requested_functions`) and therefore do resume across exactly these spellings. The same request shape is resumable against GetEBSVolumeRecommendations and refused against GetEC2InstanceRecommendations.

## Evidence

The resolved selection is computed and used for selecting, but the raw list is what is digested — `src/ops/get_ec2_instance_recommendations.rs:210-211`:
```
        let requested_arns: Vec<String> = input.instance_arns.clone().unwrap_or_default();
        let requested_instances = requested_instance_ids(&requested_arns, &account_id, &region)?;
```
`src/ops/get_ec2_instance_recommendations.rs:231-241` (the comment and the fingerprint it describes):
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
The selection is by the RESOLVED ids — `src/ops/get_ec2_instance_recommendations.rs:295-299`:
```
            .filter(|instance| {
                requested_instances
                    .as_ref()
                    .is_none_or(|wanted| wanted.contains(&instance.instance_id))
            })
```
and the resolution drops another Region's ARN entirely — `src/ops/get_ec2_instance_recommendations.rs:464-474`:
```
    for arn in instance_arns {
        let Some(instance) = crate::state::parse_instance_arn(arn) else { ... };
        if instance.account_id != account_id { return Err(foreign_account()); }
        if instance.region == region {
            instance_ids.push(instance.instance_id.to_string());
        }
    }
```
The sibling readers digest the resolved selection instead — `src/ops/get_ebs_volume_recommendations.rs:205-223`:
```
        let requested_volumes =
            requested_volume_ids(input.volume_arns.as_deref(), &account_id, &region)?;
...
        let selection_fingerprint = crate::state::fingerprint(&(
            Self::NAME,
            &account_id,
            &requested_volumes,
            crate::state::selected_list(input.filters.as_deref()),
        ));
```
(`requested_volume_ids`, `src/ops/get_ebs_volume_recommendations.rs:457-459`, likewise keeps only this Region's ids) and `src/ops/get_lambda_function_recommendations.rs:208-226`: `let requested_functions = requested_functions(...)` then `fingerprint(&(Self::NAME, &account_id, &requested_functions, &filters))`.

The crate states the rule the fingerprint exists for — `src/state.rs:2271-2282`:
```
/// An optional list member as the SELECTION it names, which is what a reader digests into
/// [`fingerprint`] rather than the member as it arrived off the wire.
/// ... so the two spellings have to digest to ONE fingerprint. Digesting the raw `Option`
/// instead renders them differently, and a token one spelling minted is then refused when
/// the walk is resumed with the other instead of resuming the same sequence.
```
and `fingerprint` is a digest of the Debug rendering (`src/state.rs:2267-2269`), so `[A]` and `[A, A]` digest differently.

Test coverage: `tests/all/shared_paging_rules.rs:750-796` (`selection_spellings`) crosses only the absent-vs-empty spellings of `instanceArns` (`list_member("GetEC2InstanceRecommendations", "instanceArns")`, forms `null` and `[]`), which the handler already digests identically because `unwrap_or_default()` maps both to an empty Vec; no test exercises a repeated or other-Region entry, so nothing pins the current behaviour.

## Steps to Reproduce

1. Start the emulator and opt the account in with UpdateEnrollmentStatus(status=Active); let the analysis become due so GetEC2InstanceRecommendations reports at least two instances.
2. Call GetEC2InstanceRecommendations with {"instanceArns": [arnA, arnB], "maxResults": 1} where arnA and arnB are two analysed instance ARNs of this Region, and keep the returned nextToken.
3. Call GetEC2InstanceRecommendations again with {"instanceArns": [arnA, arnB, arnA], "maxResults": 1, "nextToken": <that token>} — the duplicate entry selects exactly the same two instances.
4. Expected (the handler's own rule, and what GetEBSVolumeRecommendations does for the same spelling): the token resumes the walk and the second page is returned.
5. Actual: HTTP 400 InvalidParameterValueException with the crate's invalid-nextToken message, because the fingerprint digested the raw list.
6. Repeat with {"instanceArns": [arnA, arnB, <an instance ARN of another Region>]} — the extra entry is dropped by requested_instance_ids and selects nothing, yet the token is refused the same way.
