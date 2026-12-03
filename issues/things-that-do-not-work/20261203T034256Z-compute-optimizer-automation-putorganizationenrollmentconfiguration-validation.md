Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: ffa9f5c17defd9ccc0e410dd3bd2399188392a23

# The management-account refusal only fires when the Organizations store holds an organization, so the caller's own (management) account can be configured

_Filed: 2026-12-03T03:42:56Z_
_Operation: PutOrganizationEnrollmentConfiguration | Class: validation_

> _Note: this issue was identified against the code base at commit `ffa9f5c17defd9ccc0e410dd3bd2399188392a23`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PutOrganizationEnrollmentConfiguration` must refuse a target that names the management account. The handler decides which account that is by asking the ORGANIZATIONS store for its master account (`hierarchy.is_management_account(&target_id)`). That store is empty until `organizations:CreateOrganization` has been called, and the crate itself documents that an empty hierarchy carries NO `management_account_id`, so `is_management_account` answers false for every target. In that state a put whose `target` is `{"accountId": <the account this emulator serves>}` is accepted and a configuration IS stored on the management account: it is then reported by `ListOrganizationEnrollmentConfigurations`, becomes the `Applied` source of that account's effective organization rule mode, and — via `put_organization_enrollment_configuration`'s covered-accounts loop — drops the rule mode stored on the account's own enrollment entry.

The rest of this crate does NOT resolve the management account that way: `AssociateAccounts`, `DisassociateAccounts`, `ListAccounts` and `ListOrganizationEnrollmentConfigurations` all state flatly that the one account this emulator serves IS the organization's management account, which is why they can never raise `NotManagementAccountException`. The put is the only path that makes the same fact conditional on a second service's store, and the condition is false in the default state.

## Evidence

Smithy, `smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`: "Organization enrollment configurations can't be created for the management account."

The handler's guard — services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/ops/put_organization_enrollment_configuration.rs:210-220:
```
// "Organization enrollment configurations can't be created for the
// management account." The management account is the one the
// organization itself names as its master account, read from the
// Organizations store rather than assumed here, so a request targeting
// it is refused and stores nothing.
let hierarchy = crate::state::OrganizationHierarchy::read(&*self.engine);
if hierarchy.is_management_account(&target_id) {
```

What that answers when no organization exists — src/state/organization_enrollment.rs:194-196:
```
/// Empty (`root_id` and `management_account_id` absent, no OUs, no accounts)
/// while that store holds no organization, which is the state an account that
/// has never called `organizations:CreateOrganization` is in.
```
and src/state/organization_enrollment.rs:271-274:
```
/// Is `account_id` this organization's management account?
pub fn is_management_account(&self, account_id: &str) -> bool {
    self.management_account_id.as_deref() == Some(account_id)
}
```

The sibling handlers' contradicting premise — src/ops/associate_accounts.rs:228-232:
```
// `NotManagementAccountException` is the refusal for a caller that is
// neither the management account nor a delegated administrator. This
// emulator serves exactly one account (`state::caller_account_id`), which
// is the organization's management account, so no request can reach that
// refusal.
```
(the same sentence appears in src/ops/list_accounts.rs:219-224 and src/ops/list_organization_enrollment_configurations.rs:218-221).

The write that then lands on the management account — src/state/organization_enrollment.rs:484-504 (`for account_id in self.accounts_covered_by(hierarchy, target_id) { … enrollment.organization_rule_mode.take() … }` then `insert(target_id, …)`), with `accounts_covered_by` including the target itself (`account_id.as_str() == target_id`, src/state/organization_enrollment.rs:650).

Test coverage: `grep -r management_account tests/` over this crate's suite returns nothing — no test exercises this refusal at all, so nothing pins the current behaviour.

## Steps to Reproduce

1. Start the emulator and do NOT call organizations:CreateOrganization, so the Organizations store holds no organization (the default state most of this crate's own test harnesses use).
2. Call ComputeOptimizerAutomationService.UpdateEnrollmentConfiguration with {"status":"Active"} to open the service-wide enrollment gate.
3. Call ComputeOptimizerAutomationService.PutOrganizationEnrollmentConfiguration with {"target":{"accountId":"<the account id this emulator serves>"},"organizationRuleMode":"NoneAllowed"}.
4. Observe HTTP 200 instead of the documented refusal of a management-account target.
5. Call ListOrganizationEnrollmentConfigurations and observe the stored configuration whose targetId is the management account; call GetEnrollmentConfiguration and observe its organizationRuleMode now sourced from that configuration.
