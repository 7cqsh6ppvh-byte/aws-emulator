Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 352040c154661a6cf5de7694a264fedf58d8388b

# savingsEstimationMode is stored for any caller, although its own member doc restricts activation to the organization's management account or delegated administrator

_Filed: 2026-12-06T12:47:06Z_
_Operation: PutRecommendationPreferences | Class: validation_

> _Note: this issue was identified against the code base at commit `352040c154661a6cf5de7694a264fedf58d8388b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PutRecommendationPreferences` validates every modelled restriction on its preference members EXCEPT the role restriction the model states for `savingsEstimationMode`.

`request_rejection` builds an explicit table of per-preference restrictions and deliberately leaves `savingsEstimationMode` out of it, on the ground that the preference applies to every RESOURCE TYPE. That ground is correct for the resource-type dimension, but the member's model documentation also states WHO may activate the preference — "Only the account manager or delegated administrator of your organization can activate this preference" — and that condition is checked nowhere in the handler, in `state::PreferenceRecord::apply`, or anywhere else in the crate. A caller that manages no organization sends `{"resourceType":"EbsVolume","savingsEstimationMode":"AfterDiscounts"}` and gets HTTP 200; the record is stored, reported back by `GetRecommendationPreferences`, and goes on to activate the after-discount savings members on every recommendation reader (`reports_savings_after_discounts`).

The same handler, two statements later, DOES apply exactly this role test for the other model sentence that restricts a write by caller role — `guard.organization_scope_rejection(input.scope.as_ref())`, built on `manages_an_organization()`, which the state module documents as "The ONE test for the whole crate, so every operation whose surface is served only to a management account ... judges the caller the same way". So the helper this check needs already exists and is already called from this very function for the sibling rule; only the `savingsEstimationMode` sentence is left unenforced.

Note for whoever fixes this: `tests/all/unrestricted_preference_resource_types.rs::savings_estimation_mode_is_settable_for_every_resource_type` currently asserts HTTP 200 for a STANDALONE caller (`let router = emulator();`), but its stated reason is purely about resource types ("a preference the service restricts nowhere is accepted and stored for every `ResourceType`"), not about the caller's role — it says nothing about the role condition quoted below. That test uses the standalone `emulator()` while `tests/all/harness.rs:1085` already provides `management_account_emulator()` for the organization-role cases.

## Evidence

The model sentence that states the rule — `smithy_query(query="doc", shape="PutRecommendationPreferencesRequest", member="savingsEstimationMode")`:
```
The status of the savings estimation mode preference to create or update.
Specify the AfterDiscounts status to activate the preference, or specify BeforeDiscounts to deactivate the preference.
Only the account manager or delegated administrator of your organization can activate this preference.
```

The handler's restriction table, which omits the member entirely — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/put_recommendation_preferences.rs:372-376:
```
    // so no preference's restriction can drift from another's, each row naming the preference
    // as a `RecommendationPreferenceName`, the model's own name for a recommendation
    // preference, which is how the sentence names it. A preference that applies to every
    // resource type is absent from the table — `savingsEstimationMode`, carried by every
    // effective-preferences shape in the model, and the status switch `inferredWorkloadTypes`,
```
and the merge that then stores it unconditionally — src/state.rs:754-756:
```
        if input.savings_estimation_mode.is_some() {
            self.savings_estimation_mode = input.savings_estimation_mode.clone();
        }
```

The SAME handler applying the crate's role gate for the other caller-role sentence — src/ops/put_recommendation_preferences.rs:258-267:
```
        if let Some(message) = guard.organization_scope_rejection(input.scope.as_ref()) {
            return Err(
                PutRecommendationPreferencesErrorModeled::InvalidParameterValueException(
                    InvalidParameterValueException {
                        message: Some(message.to_string()),
                    },
                )
                .into(),
            );
        }
```

The shared role test it is built on — src/state.rs:4332-4345:
```
    /// Whether the account this service answers for MANAGES an organization — whether it is
    /// an organization's management account or delegated administrator.
    ...
    /// test for the whole crate, so every operation whose surface is served only to a
    /// management account — the reader of the organization's enrollment statuses, and every
    /// operation taking the organization-wide `includeMemberAccounts` — judges the caller the
    /// same way.
    pub fn manages_an_organization(&self) -> bool {
        !self.organization_members.is_empty()
    }
```

Test coverage: tests/all/unrestricted_preference_resource_types.rs:49-97 pins the 200 for a standalone caller but states its reason only in resource-type terms (module doc, lines 5-14); tests/all/reported_defaults_and_preference_validation.rs:410-415 records only that "`savingsEstimationMode` is restricted to no resource type at all". No test in tests/all exercises the caller-role condition for this member.

## Steps to Reproduce

1. Boot the emulator with Compute Optimizer mounted as a STANDALONE account (the default: `crate::state::OrganizationMemberStore` holds no member account, so `manages_an_organization()` is false).
2. Call UpdateEnrollmentStatus with {"status":"Active","includeMemberAccounts":false} to pass the opt-in gate.
3. Call PutRecommendationPreferences with {"resourceType":"EbsVolume","savingsEstimationMode":"AfterDiscounts"}.
4. Observe HTTP 200 with an empty body: the preference the member documents as activatable only by "the account manager or delegated administrator of your organization" was accepted from a caller that manages no organization.
5. Call GetRecommendationPreferences with {"resourceType":"EbsVolume"} and observe the stored record reported back with savingsEstimationMode=AfterDiscounts.
6. Contrast with the sibling rule in the same handler: PutRecommendationPreferences with {"resourceType":"EbsVolume","scope":{"name":"Organization","value":"ALL_ACCOUNTS"},"savingsEstimationMode":"AfterDiscounts"} is refused 400 InvalidParameterValueException by guard.organization_scope_rejection for the same caller.
