Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 637b2ac99e810260d2e4ba6537e4e3c8f9003514

# A put enables Automation for EVERY member account the target reaches, although the operation documents enabling it only for affected member accounts "that have opted in to Compute Optimizer" — a clause the crate's own quotation of the same sentence drops

_Filed: 2026-12-04T14:36:00Z_
_Operation: PutOrganizationEnrollmentConfiguration | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `637b2ac99e810260d2e4ba6537e4e3c8f9003514`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PutOrganizationEnrollmentConfiguration` performs two writes: it stores the organization rule mode on the target, and it enables Automation for the member accounts the target affects. The second half is applied to every member account the Organizations hierarchy places at or under the target, with no test of whether that account has opted in to Compute Optimizer at all — the restriction the operation's own documentation sentence states.

The model sentence is: "The organization enrollment configuration sets the organization rule mode on the specified account, organizational unit (OU), or organization root and enables Automation for affected member accounts **that have opted in to Compute Optimizer**, including accounts that join later." The relative clause is restrictive: the accounts whose Automation is enabled are the affected member accounts that have opted in.

The implementation applies no such restriction. `put_organization_enrollment_configuration` loops over `hierarchy.member_accounts_affected_by(target_id)` — which is read straight out of the Organizations control plane's `account_parents`, filtered only by the management-account test — and calls `enable_automation` on each. `enable_automation` creates the enrollment entry when the store has none (`self.enrollments.entry(account_id.to_string()).or_default()`), writes `ENROLLED_STATUS` and records that account's analysed recommended-action inventory. Its own doc states the consequence explicitly: "An account the enrollment store has no entry for GAINS one: the entry is what makes the account one this service knows and reports".

So a single put on the organization root turns every account the organization holds — including accounts that have never called any Compute Optimizer or Compute Optimizer Automation operation — into an account this service reports with `status: "Active"` in `ListAccounts`, whose analysed inventory `ListRecommendedActions` and both previews report, and in which `StartAutomationEvent` / `RollbackAutomationEvent` may act (the `AnyAllowed` mode the put writes satisfies `may_initiate_in`). Nothing in the request or in the store said those accounts had opted in to anything.

The reason the gap went unseen is visible in the crate itself: three places quote this very sentence and all three cut the quotation off at exactly the word before the qualifier ("…and enables Automation for affected member accounts"), including the test suite that pins the behaviour — so the suite's stated reason is a truncated form of the sentence that contradicts it. The fact the qualifier turns on is representable in this repo the same way the hierarchy already is: the sibling Compute Optimizer crate holds per-account enrollment (`Enrollment` / `MemberAccountEnrollment` with a `status`), and this crate already reads two other services' stores (`sts_state`, `organizations_state`) through `OrganizationHierarchy::read`.

## Evidence

The modelled sentence, verbatim — `smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`:

> "Creates or updates an organization enrollment configuration. The organization enrollment configuration sets the organization rule mode on the specified account, organizational unit (OU), or organization root and enables Automation for affected member accounts **that have opted in to Compute Optimizer**, including accounts that join later. Changes on an OU or the organization root can take up to 5 minutes. …"

The handler that performs the write —
services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/ops/put_organization_enrollment_configuration.rs:259-271
```
                // Stores the configuration AND enables Automation for the
                // member accounts the target affects — the two halves of the
                // documented sentence, written together so no reader can report
                // a node whose configuration enables Automation beside an
                // account under it for which it is off
                // (`crate::state::…::put_organization_enrollment_configuration`).
                guard.put_organization_enrollment_configuration(
                    &hierarchy,
                    &target_id,
                    target_type,
                    &organization_rule_mode,
                    crate::state::now(),
                );
```

The enabling half, applied to every affected account with no opt-in test —
services/.../src/state/organization_enrollment.rs:557-563
```
        // The enabling half of the documented sentence. The accounts come from
        // the organization's own records rather than from the request, so this
        // grows the enrollment store by no more than the member accounts that
        // organization holds.
        for account_id in hierarchy.member_accounts_affected_by(target_id) {
            self.enable_automation(&account_id, at);
        }
```

The set it is applied to — every account the Organizations records place at or under the target, filtered only by the management-account rule —
services/.../src/state/organization_enrollment.rs:344-357
```
    pub fn member_accounts_affected_by(&self, target_id: &str) -> Vec<String> {
        self.account_parents
            .keys()
            .filter(|account_id| !self.is_management_account(account_id))
            .filter(|account_id| {
                account_id.as_str() == target_id
                    || self
                        .ancestors_of(account_id)
                        .iter()
                        .any(|ancestor| ancestor == target_id)
            })
            .cloned()
            .collect()
    }
```

What the write does to an account this service has never seen —
services/.../src/state/automation_enablement.rs:53-57
```
    /// An account the enrollment store has no entry for GAINS one: the entry is
    /// what makes the account one this service knows and reports
    /// ([`Self::accounts_in_order`]), and an account reported as enabled must be
    /// reported at all.
```
services/.../src/state/automation_enablement.rs:63-76
```
        let enrollment = self.enrollments.entry(account_id.to_string()).or_default();
        let mut changed = false;
        if enrollment.status != ENROLLED_STATUS {
            enrollment.status = ENROLLED_STATUS.to_string();
            changed = true;
        }
        …
        self.ensure_recommended_action_inventory(account_id);
```

The three TRUNCATED quotations of the same sentence, each stopping at the clause that restricts it —
services/.../src/state/organization_enrollment.rs:9-12
```
//! supplies the organization rule mode of every account that target covers:
//! "The organization enrollment configuration sets the organization rule mode on
//! the specified account, organizational unit (OU), or organization root and
//! enables Automation for affected member accounts"
```
services/.../src/state/automation_enablement.rs:9-13
```
//! it) and `PutOrganizationEnrollmentConfiguration`, whose configuration "sets
//! the organization rule mode on the specified account, organizational unit (OU),
//! or organization root and enables Automation for affected member accounts"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`).
```
services/.../src/state/organization_enrollment.rs:527-535
```
    /// And the configuration ENABLES Automation for the member accounts it
    /// affects — "sets the organization rule mode on the specified account,
    /// organizational unit (OU), or organization root and enables Automation for
    /// affected member accounts"
    /// (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`)
```

Test coverage: the behaviour is pinned, but its stated reason is that same truncated quote, so the full model sentence contradicts the reason —
services/.../tests/all/organization_configuration_enables_automation.rs:6-18
```
//! RULE: storing an organization enrollment configuration enables the Automation
//! feature for every member account the organization places at or under the
//! configuration's target — the account's enrollment reports the enabled status
//! and the recommended actions the analysis that enrollment starts produces are
//! recorded for it — whichever organization rule mode the configuration names,
//! and never for the organization's management account. "The organization
//! enrollment configuration sets the organization rule mode on the specified
//! account, organizational unit (OU), or organization root and enables Automation
//! for affected member accounts"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
```
No row of that suite gives any account a Compute Optimizer opt-in before the put, and no test asserts that an account which has opted in to nothing is left alone.

The fact the qualifier turns on already exists in the repo, and this crate already reads sibling stores —
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/state.rs:284-289 (`pub struct Enrollment { … pub status: String, … }`), :429-435 (`pub struct MemberAccountEnrollment { … pub status: String, … }`)
services/.../src/state/organization_enrollment.rs:29 (`use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;`)

## Steps to Reproduce

1. Create an organization so a root exists (`AWSOrganizationsV20161128.CreateOrganization` with `{}`), and place a member account `111122223333` under the new root `r-xxxx` in the Organizations store the way tests/all/organization_configuration_enables_automation.rs does (that suite records the hierarchy directly because Organizations' CreateAccount/MoveAccount are not implemented yet).
2. As the management account, open this service's gate: POST `/` with `X-Amz-Target: ComputeOptimizerAutomationService.UpdateEnrollmentConfiguration` and body `{"status":"Active"}`.
3. Leave `111122223333` opted in to NOTHING: no `ComputeOptimizerService.UpdateEnrollmentStatus`, no Automation `UpdateEnrollmentConfiguration`, no `AssociateAccounts` for it.
4. POST `/` with `X-Amz-Target: ComputeOptimizerAutomationService.PutOrganizationEnrollmentConfiguration` and body `{"target":{"organizationalUnitId":"r-xxxx"},"organizationRuleMode":"AnyAllowed"}` — answered 200.
5. Call `ListAccounts {}`: the row for `111122223333` now reports `status: "Active"`, i.e. Automation enabled, for an account that has opted in to Compute Optimizer nowhere.
6. Call `ListRecommendedActions {}`: the analysed inventory of `111122223333` is reported, and `StartAutomationEvent {"recommendedActionId":"<one of its ids>"}` is answered 200 — the put also made that account automatable.
7. Compare with the model sentence for this operation, which enables Automation for "affected member accounts that have opted in to Compute Optimizer": an affected account that has not opted in should keep the enrollment it had (none), while the rule-mode half of the put still applies.
