Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 29477dc8b0eb3d30b91c8ab1c3717fe5e361b0e8

# The preview page token digests each criteria condition's `values` as the request spells it, so a permuted or repeat-carrying re-spelling of an identical selection cannot resume the walk

_Filed: 2026-11-30T01:19:16Z_
_Operation: ListAutomationRulePreview | Class: pagination_

> _Note: this issue was identified against the code base at commit `29477dc8b0eb3d30b91c8ab1c3717fe5e361b0e8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both preview operations bind their `nextToken` to `preview_selection_fingerprint(Self::NAME, &scope, &recommendedActionTypes, &criteria)`. That helper canonicalises the account scope and the requested action-type list as SETS (`canonical_membership`), but passes the `criteria` through `canonical_criteria`, which only replaces a criterion holding ZERO conditions with an absent one. Each condition's `values` list — and the order of the conditions inside one criterion — is digested exactly as the request spelled it.

Every criteria evaluator in this crate reads a condition's `values` purely by MEMBERSHIP (`values.iter().any(..)` / `values.contains(..)`), and `action_matches_criteria` requires ALL conditions of a criterion to hold, so neither the order of the values inside one condition, a value repeated in it, nor the order of two conditions inside one criterion can change which actions are previewed or the order they are served in. Two such requests therefore page over one and the same sequence, yet digest to two different fingerprints: a `nextToken` minted under `criteria.region[0].values = ["us-east-1","eu-west-1"]` is refused with 400 `InvalidParameterValueException` ("Member must be a token returned for the same rule type, action types and criteria") when the next page is asked for with `["eu-west-1","us-east-1"]`, instead of serving the next page of that walk.

That contradicts the rule this crate states for itself in two places: `canonical_membership` says what a page token digests for a membership-read member is the SET, "which is what makes two spellings of one selection continue ONE walk", and `preview_selection_fingerprint` claims "Two spellings of one selection therefore digest to one fingerprint and continue one walk" and that "the normalisation matches every other paginated listing of this service, which digests ... its filter list as the selection it performs (`canonical_filters`)" — while `canonical_filters` does run every filter's `values` through `canonical_membership` and `canonical_criteria` does not. The preview is the only paginated query member of this service whose membership-read value list is digested raw.

The same gap reaches `ListAutomationRulePreviewSummaries`, which calls the same helper (src/ops/list_automation_rule_preview_summaries.rs:231-236).

## Evidence

The rule the crate states for a membership-read query member — services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state.rs:558-579:
```
/// `values` as the SET the walk reads it as: every distinct entry once, in one
/// order.
///
/// A query member a walk reads only by MEMBERSHIP — `contains`, or `any` over
/// its entries — names a set, not a sequence: neither the order the request
/// spells the entries in nor an entry it repeats changes which items are
/// selected, and the order a page advances in is the store's record order. So
/// what a page token digests for such a member is the set ([`page_fingerprint`]),
/// which is what makes two spellings of one selection continue ONE walk.
...
pub fn canonical_membership(values: &[String]) -> Vec<String> {
```

What the preview fingerprint claims — src/state.rs:1861-1878:
```
/// What it digests is the selection as [`previewed_actions`] PERFORMS it: the
/// accounts the rule type and `organizationScope` derive to
/// ([`preview_account_scope`]) as the SET of accounts they cover, the requested
/// action types as the SET the selection tests membership of
/// ([`canonical_membership`] for both), and the criteria after defaulting and
/// with every criterion that constrains nothing spelled one way
/// ([`canonical_criteria`]) — never the raw optional request members. Two
/// spellings of one selection therefore digest to one fingerprint and continue
/// one walk ... and the normalisation matches every other
/// paginated listing of this service, which digests its optional query member
/// after `unwrap_or_default` and its filter list as the selection it performs
/// ([`canonical_filters`]).
```

What it actually does for the criteria — src/state.rs:1895-1916:
```
/// `criteria` with every criterion that constrains nothing spelled the ONE way
/// the selection reads it: absent.
...
fn canonical_criteria(criteria: &Criteria) -> Criteria {
    let mut canonical = criteria.clone();
    drop_unconstraining(&mut canonical.region);
    ...
    canonical
}
```
and src/state.rs:1918-1926, which only clears an EMPTY condition list:
```
/// Spell a criterion that holds no condition the way an absent one is spelled.
fn drop_unconstraining<T>(criterion: &mut Option<Vec<T>>) {
    if criterion
        .as_ref()
        .is_some_and(|conditions| conditions.is_empty())
```

The sibling it claims to match DOES canonicalise its values — src/state.rs:631-647:
```
pub fn canonical_filters<F: SelectionFilter>(filters: &[F]) -> Vec<F> {
    let mut canonical: Vec<F> = filters
        .iter()
        .map(|filter| {
            filter
                .clone()
                .with_filter_values(canonical_membership(filter.filter_values()))
        })
```

That the condition values really are read by MEMBERSHIP — src/state.rs:2825-2849:
```
fn string_comparison_holds(comparison: &str, attribute: Option<&str>, values: &[String]) -> bool {
    ...
        "StringEquals" => values.iter().any(|value| value == attribute),
        "StringNotEquals" => !values.iter().any(|value| value == attribute),
```
and src/state.rs:2904-2918:
```
fn numeric_comparison_holds(comparison: &str, attribute: Option<f64>, values: &[f64]) -> bool {
    ...
        "NumericEquals" => values.contains(&attribute),
        "NumericLessThan" => values.iter().any(|value| attribute < *value),
```
and that all conditions of a criterion are ANDed regardless of order — src/state.rs:2718-2723:
```
/// A criterion holds a LIST of conditions and `criteria` holds several
/// criterions: all of them must hold (AND), while the values inside one
/// condition are alternatives (OR).
```

The refusal the mismatch produces — src/ops/list_automation_rule_preview.rs:226-247:
```
        let selection_fingerprint = crate::state::preview_selection_fingerprint(
            Self::NAME,
            &scope,
            &input.recommended_action_types,
            &criteria,
        );
        let cursor =
            crate::state::page_entry_cursor(input.next_token.as_deref(), &selection_fingerprint)
                .map_err(|refusal| match refusal {
                    crate::state::PageEntryRefusal::Unissued => unissued_token(),
                    crate::state::PageEntryRefusal::OtherQuery => {
                        invalid_parameter(crate::state::constraint_report(
                            "nextToken",
                            "Member must be a token returned for the same rule type, action types \
                             and criteria",
                        ))
                    }
                })?;
```

Test coverage: no test pins the accepted behaviour. tests/all/preview_page_token_selection.rs:263-311 (`equivalent_spellings`) re-spells only `criteria` absent vs `{}`, a criterion carrying no condition, and the organization scope — never a permuted/repeat-carrying condition `values` list; tests/all/preview_page_token_selection.rs:315-347 (`different_selections`) only changes the compared value or the comparison operator. The crate's own membership-token suite states the rule and lists exactly which members it covers — tests/all/membership_page_token_spellings.rs:7-23: "a filter holds when the item's value is among that filter's values ... So neither the order of such a list nor an entry repeated in it can change which items a walk serves or the order it serves them in: two such spellings name ONE selection and continue ONE walk" over "a preview's `recommendedActionTypes`, its `organizationScope.accountIds`, the filter list of each filtered listing" — the preview's criteria condition values are absent from that table.

## Steps to Reproduce

1. Start the emulator and opt the calling account in: POST / with X-Amz-Target: ComputeOptimizerAutomationService.UpdateEnrollmentConfiguration and body {"status":"Active"} (this records the account's recommended-action inventory, which spans us-east-1, eu-west-1 and us-west-2).
2. POST / with X-Amz-Target: ComputeOptimizerAutomationService.ListAutomationRulePreview and body {"ruleType":"AccountRule","recommendedActionTypes":["UpgradeEbsVolumeType","SnapshotAndDeleteUnattachedEbsVolume"],"criteria":{"region":[{"comparison":"StringEquals","values":["us-east-1","eu-west-1"]}]},"maxResults":1}. Note the returned nextToken.
3. POST / with the same target and body {"ruleType":"AccountRule","recommendedActionTypes":["UpgradeEbsVolumeType","SnapshotAndDeleteUnattachedEbsVolume"],"criteria":{"region":[{"comparison":"StringEquals","values":["eu-west-1","us-east-1"]}]},"maxResults":1,"nextToken":"<the token from step 2>"}.
4. Expected (per state.rs:558-579 and state.rs:1861-1878, which say a membership-read list is digested as its SET so two spellings of one selection continue ONE walk): HTTP 200 with the second page of that walk — the two value lists select the identical actions in the identical order.
5. Actual: HTTP 400 InvalidParameterValueException, "...Value at 'nextToken' failed to satisfy constraint: Member must be a token returned for the same rule type, action types and criteria".
6. The same happens for values ["us-east-1"] vs ["us-east-1","us-east-1"], and for two conditions inside one criterion presented in the opposite order; and identically through ListAutomationRulePreviewSummaries, which calls the same helper at src/ops/list_automation_rule_preview_summaries.rs:231-236.
