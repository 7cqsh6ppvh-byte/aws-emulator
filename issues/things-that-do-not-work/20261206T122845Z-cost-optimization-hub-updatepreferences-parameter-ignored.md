Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: f7142a3f2b37d5819e56faf8570c1c908d94dca8

# preferredCommitment is stored and echoed but reaches no recommendation: the Savings Plans row always reports ThreeYears/AllUpfront

_Filed: 2026-12-06T12:28:45Z_
_Operation: UpdatePreferences | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `f7142a3f2b37d5819e56faf8570c1c908d94dca8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdatePreferences` persists `preferredCommitment` (term + paymentOption) in the account's `Preferences` record and `GetPreferences`/`UpdatePreferences` echo it back, but nothing else in the crate ever reads it. Every recommendation figure and every `ResourceDetails` configuration is computed without it, so the one commitment-purchase recommendation in the catalog reports `term = "ThreeYears"`, `paymentOption = "AllUpfront"` and the summary string "ThreeYears, AllUpfront, 1.20 USD/hour" no matter what the account stored.

Concretely: after `UpdatePreferences {"preferredCommitment": {"term": "OneYear", "paymentOption": "NoUpfront"}}` succeeds (and `GetPreferences` reports OneYear/NoUpfront), `GetRecommendation` / `ListRecommendations` for `compute-savings-plan-recommendation` still present a ThreeYears/AllUpfront commitment, its hourly commitment and its savings unchanged. The member is therefore dropped from every computation the model says it governs: the preference and the recommendations the preference is about disagree with each other inside one emulator.

The crate's own state module documents exactly this data flow — only `savingsEstimationMode` reaches the recommendation readers — so `preferredCommitment` is write-and-echo only.

## Evidence

Smithy, operation doc (`smithy_query(query="doc", shape="UpdatePreferences")`), verbatim:
  "Updates a set of preferences for an account in order to add account-specific preferences into the service. These preferences impact how the savings associated with recommendations are presented."

Smithy, `smithy_query(query="doc", shape="UpdatePreferencesRequest", member="preferredCommitment")`, verbatim:
  "Sets the preferences for how Reserved Instances and Savings Plans cost-saving opportunities are prioritized in terms of payment option and term length."

Smithy, `smithy_query(query="shape", shape="PreferredCommitment")`, member `term`, verbatim:
  "The preferred length of the commitment period. If the value is null, it will default to `ThreeYears` (highest savings) where applicable."
and member `paymentOption`: "The preferred upfront payment structure for commitments. If the value is null, it will default to `AllUpfront` (highest savings) where applicable."

What the handler does with it — src/ops/update_preferences.rs:252-257:
```
            let preferences = store.preferences.entry(account_id.clone()).or_default();
            preferences.merge(
                input.savings_estimation_mode,
                input.member_account_discount_visibility,
                input.preferred_commitment,
            );
```
and src/state.rs:243-252 stores it unread:
```
        if let Some(commitment) = preferred_commitment {
            let mut stored = self.preferred_commitment.take().unwrap_or_default();
            if let Some(term) = commitment.term {
                stored.term = Some(term);
            }
...
            self.preferred_commitment = Some(stored);
        }
```

The only consumers are the two echoes — `grep -n preferred_commitment src/`: src/state.rs (field, merge, `effective`), src/ops/get_preferences.rs:171 (`preferred_commitment: effective.preferred_commitment`), src/ops/update_preferences.rs:266 (`preferred_commitment: stored.preferred_commitment`). No recommendation path mentions it.

The commitment the recommendation reports is a fixed seed value — src/state.rs:1712-1722:
```
            recommended_resource_summary: "ThreeYears, AllUpfront, 1.20 USD/hour".to_string(),
            current_resource_config: ResourceConfig::ComputeSavingsPlans {
                term: "ThreeYears".to_string(),
                payment_option: "AllUpfront".to_string(),
                hourly_commitment: "0.00".to_string(),
            },
            recommended_resource_config: ResourceConfig::ComputeSavingsPlans {
                term: "ThreeYears".to_string(),
                payment_option: "AllUpfront".to_string(),
                hourly_commitment: "1.20".to_string(),
            },
```
and src/state.rs:913-922 copies those fixed values straight onto the wire (`ComputeSavingsPlansConfiguration { term: Some(term.clone()), payment_option: Some(payment_option.clone()), .. }`), with no reference to any stored preference.

The crate's own description of which preference reaches the readers — src/state.rs:15-19:
  "`preferences` — one [`Preferences`] per account id, written by `UpdatePreferences` and read by `GetPreferences` (and by the recommendation readers, because `savingsEstimationMode` decides whether the figures they report are before or after discounts)."

Test coverage: tests/all/preference_writes.rs:195-207 and tests/all/cost_optimization_hub.rs:772-828 pin only the merge-and-echo of `preferredCommitment` (including the quoted ThreeYears/AllUpfront defaults at tests/all/preference_writes.rs:45-48); no test asserts any effect of the preference on a recommendation, and tests/all/commitment_purchase_savings.rs exercises the Savings Plans row without ever setting the preference.

## Steps to Reproduce

1. Boot the emulator and call UpdateEnrollmentStatus {"status":"Active"} so the recommendation catalog becomes readable.
2. POST / with X-Amz-Target: CostOptimizationHubService.UpdatePreferences and body {"preferredCommitment":{"term":"OneYear","paymentOption":"NoUpfront"}} — 200, and GetPreferences now reports preferredCommitment = {term: OneYear, paymentOption: NoUpfront}.
3. Call ListRecommendations (includeAllRecommendations=true) and find the row whose resourceId is "compute-savings-plan-recommendation"; note recommendedResourceSummary is still "ThreeYears, AllUpfront, 1.20 USD/hour".
4. Call GetRecommendation with that recommendationId: recommendedResourceDetails.computeSavingsPlans.configuration.term is "ThreeYears" and .paymentOption is "AllUpfront", and estimatedMonthlySavings is unchanged from the pre-preference call — the stored preference changed nothing about how the Savings Plans opportunity is presented.
