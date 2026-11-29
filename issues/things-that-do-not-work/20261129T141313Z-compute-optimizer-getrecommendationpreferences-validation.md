Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 12e294df253c5f5a38963834ea7e17e6d992130f

# An Organization-level scope is answered 200 for a caller that manages no organization, the one caller the crate's shared organization-scope gate refuses

_Filed: 2026-11-29T14:13:13Z_
_Operation: GetRecommendationPreferences | Class: validation_

> _Note: this issue was identified against the code base at commit `12e294df253c5f5a38963834ea7e17e6d992130f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetRecommendationPreferences` validates its `scope` with `crate::state::scope_rejection` only — the well-formedness rule (name/value paired, `Organization` ⇒ `ALL_ACCOUNTS`, `AccountId` ⇒ 12 digits, `ResourceArn` ⇒ an EC2/ASG ARN). It never asks the crate's second scope rule, `organization_scope_rejection`, which judges whether the CALLER may address the organization level at all.

Its sibling `PutRecommendationPreferences` does ask it, on the same `Scope` object, and refuses a caller that manages no organization with the crate's one wording for the condition. So in a standalone-account emulator (the default: `OrganizationMemberStore::default()` is empty, and `manages_an_organization()` is `!self.organization_members.is_empty()`), the two preference operations judge one and the same `{"name":"Organization","value":"ALL_ACCOUNTS"}` scope in opposite ways: the write is refused 400, while the read is answered 200 with an empty `recommendationPreferencesDetails` list — an authoritative-looking "your organization has no preference of this resource type" for an organization this service records nothing about and that the caller is not the management account of.

This is not about a write vs a read: this crate already refuses a NON-write organization-wide surface to the same caller by the same test. `GetEnrollmentStatusesForOrganization` is a pure reader and refuses a caller that does not manage an organization, calling `manages_an_organization()` — the very predicate `organization_scope_rejection` is built on, whose own doc calls it "The ONE test for the whole crate, so every operation whose surface is served only to a management account ... judges the caller the same way". `GetRecommendationPreferences` is the organization-level preference surface and is the one that skips it.

The operation's own `scope` member documents the restriction in the same words `PutRecommendationPreferences$scope` uses, which is what the shared helper quotes.

Note: an existing open issue covers the identical skip in `DeleteRecommendationPreferences` (20261128T165125Z-compute-optimizer-deleterecommendationpreferences-validation). This is the remaining third caller of the rule, a different operation, and is not covered by it.

## Evidence

Smithy model, `GetRecommendationPreferencesRequest$scope` (smithy_query query="doc"): "An object that describes the scope of the recommendation preference to return. You can return recommendation preferences that are created at the organization level (for management accounts of an organization only), account level, and resource level."

The gate exists and is documented as the crate's rule —
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/state.rs:4160-4177:
```
/// Why a `scope` a preference WRITE carries cannot be honoured, or `None` when it can.
///
/// An organization-level scope ([`SCOPE_ORGANIZATION`]) states a preference for every
/// account of an organization, which the model admits for one caller only: "You can create
/// recommendation preferences at the organization level (for management accounts of an
/// organization only), account level, and resource level"
/// (`PutRecommendationPreferences$scope`). A caller that manages no organization
/// ([`manages_an_organization`](Self::manages_an_organization)) has no organization to set a
/// preference for, so the write is refused ...
pub fn organization_scope_rejection(&self, scope: Option<&Scope>) -> Option<&'static str> {
    let names_the_organization =
        scope.and_then(|scope| scope.name.as_deref()) == Some(SCOPE_ORGANIZATION);
    (names_the_organization && !self.manages_an_organization())
        .then_some(INCLUDE_MEMBER_ACCOUNTS_MESSAGE)
}
```

The sibling WRITE applies it —
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/put_recommendation_preferences.rs:255-264:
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

This handler applies only the well-formedness half —
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_recommendation_preferences.rs:189-207 (the ONLY scope check in the file; `organization_scope_rejection` appears nowhere in it):
```
        // A malformed request — a bad scope or a forged token — is refused before the
        // store is read, so InvalidParameterValueException takes precedence over the
        // opt-in gate below, as it does in the other preference operations.
        if let Some(reason) = crate::state::scope_rejection(input.scope.as_ref()) {
            ...
        }
        let scope = crate::state::selected_scope(input.scope.as_ref());
```
and then answers whatever the store holds at that key:
get_recommendation_preferences.rs:258-287 (`selected` ... `Ok(GetRecommendationPreferencesOutput { next_token, recommendation_preferences_details: Some(details) })`).

A pure READER of this crate already refuses the same caller by the same predicate —
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_enrollment_statuses_for_organization.rs:253-255:
```
        if !guard.manages_an_organization() {
            return Err(not_a_management_account());
        }
```
and state.rs:4110-4117: "The ONE test for the whole crate, so every operation whose surface is served only to a management account ... judges the caller the same way. pub fn manages_an_organization(&self) -> bool { !self.organization_members.is_empty() }".

The default store records no member account, so the default emulator manages no organization — state.rs:3746: `organization_members: OrganizationMemberStore::default(),`.

Test coverage: no test pins this path. Every organization-scoped preference test builds a MANAGEMENT-account emulator first — tests/all/enrollment_and_preferences.rs:483-485: "// The least specific record in the chain below is the organization-level one, which only a management account may create. let (router, _engine) = management_account_emulator();" — so the standalone-account read of an `Organization` scope is unpinned, and fixing it changes no existing assertion.

## Steps to Reproduce

1. Start the emulator with the default Compute Optimizer store (no organization member accounts recorded, i.e. a standalone account — the harness's plain emulator, not `management_account_emulator()`).
2. Call UpdateEnrollmentStatus with {"status":"Active","includeMemberAccounts":false} so the account is opted in.
3. Call PutRecommendationPreferences with {"resourceType":"Ec2Instance","scope":{"name":"Organization","value":"ALL_ACCOUNTS"},"lookBackPeriod":"DAYS_93"} — observe HTTP 400 InvalidParameterValueException carrying crate::state::INCLUDE_MEMBER_ACCOUNTS_MESSAGE (put_recommendation_preferences.rs:255).
4. Call GetRecommendationPreferences with {"resourceType":"Ec2Instance","scope":{"name":"Organization","value":"ALL_ACCOUNTS"}}.
5. Observe HTTP 200 with "recommendationPreferencesDetails": [] — the same organization-level scope the sibling write just refused this caller is answered as an authoritative empty result, and `organization_scope_rejection` is never consulted.
6. For contrast, call GetEnrollmentStatusesForOrganization from the same caller: it is refused, by the same `manages_an_organization()` test, even though it too is a read.
