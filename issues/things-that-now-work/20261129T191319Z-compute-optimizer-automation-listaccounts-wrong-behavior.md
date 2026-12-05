Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: aac429aa1f785e48f53d540a18cc437e9038b5c9

# The management account's own AccountInfo row reports an organization enrollment configuration inherited from the organization root, although the same crate refuses to create one for it, omits the inherited status for it, and never enforces that mode on it

_Filed: 2026-11-29T19:13:19Z_
_Operation: ListAccounts | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `aac429aa1f785e48f53d540a18cc437e9038b5c9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListAccounts` builds every row through `EnrollmentConfig::to_account_info`, whose `organizationRuleMode` / `organizationRuleModeSource` come from `ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState::effective_rule_mode_for_account`. That resolution walks the organization hierarchy with `inherited_rule_mode` and applies NO management-account test, while three other places in the same crate do apply one for exactly the same question.

The Organizations control plane places the management account directly under the organization root (`CreateOrganization` inserts it into `children[root_id]` as a `CHILD_TYPE_ACCOUNT`), so `OrganizationHierarchy::ancestors_of(<management account>)` is `[root_id]`. A `PutOrganizationEnrollmentConfiguration` on the organization root therefore makes the management account's effective mode `Inherited` from that root, and `ListAccounts` reports the caller's own row as `organizationRuleMode: <the configured mode>` with `organizationRuleModeSource {sourceType: "Inherited", sourceTargetId: <root>}` — a response that asserts an organization enrollment configuration applies to the management account.

Three contradictions follow, all inside this crate:

1. The same `PutOrganizationEnrollmentConfiguration` handler refuses `target: {accountId: <management account>}` outright with `InvalidParameterValueException`, quoting the model's "Organization enrollment configurations can't be created for the management account". A configuration the service will not create for that account is nevertheless made to apply to it through its parent.

2. `organization_enrollment_configuration_status` — in the SAME file, resolving "does a configuration apply to this account?" for the SAME account — short-circuits on `hierarchy.is_management_account(account_id)` and returns `None`, on the documented ground that the member "is omitted for management accounts". So `GetEnrollmentConfiguration` for the caller simultaneously reports `organizationRuleMode` sourced from a configuration and omits `organizationEnrollmentConfigurationStatus` because no configuration applies to a management account.

3. `may_initiate_in` (and therefore `may_scope_rule_to`, `retrievable_actions`, `retrievable_events`) exempts the caller's own account from the effective mode entirely — `account_id == caller_account_id() || ...` — so after a `NoneAllowed` root configuration the listing reports the caller's account as one the management account may NOT create automation rules for, while `StartAutomationEvent`, `RollbackAutomationEvent` and `CreateAutomationRule` all keep acting in it. The one member whose whole meaning is "Specifies whether the management account can create Automation rules that implement optimization actions for this account" is reported with a value the service's own authorization never honours.

The same gap also makes `put_organization_enrollment_configuration` WRITE to the management account: `accounts_covered_by` includes it (it is under the target), so the put clears that account's direct `organizationRuleMode` and re-stamps its `lastUpdatedTimestamp`. Since `AssociateAccounts` accepts the caller's own account id (the crate's own tests send exactly that request), a root put silently drops that association record, after which `is_associated(<caller>)` is false and a later `DisassociateAccounts` reports the caller as "successfully disassociated" having changed nothing.

## Evidence

The row this operation reports is built from the inherited resolution —
services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/ops/list_accounts.rs:228
```
        let accounts = guard.accounts_in_order(at, &hierarchy);
```
services/.../src/state.rs:3700-3704
```
                enrollment.to_account_info(
                    account_id,
                    at,
                    self.effective_rule_mode_for_account(hierarchy, account_id),
                )
```
services/.../src/state.rs:1169
```
            organization_rule_mode: effective.mode,
```

The resolution itself, with NO management-account test — services/.../src/state/organization_enrollment.rs:601-617
```
    pub fn effective_rule_mode_for_account(
        &self,
        hierarchy: &OrganizationHierarchy,
        account_id: &str,
    ) -> EffectiveRuleMode {
        if let Some(stored) = self.organization_enrollment_configuration(account_id) {
            ...
        }
        if let Some(inherited) = self.inherited_rule_mode(hierarchy, account_id) {
            return inherited;
        }
```

The SAME file's other reader of "does a configuration apply to this account?", which DOES exclude it — services/.../src/state/organization_enrollment.rs:736
```
        if !hierarchy.holds_account(account_id) || hierarchy.is_management_account(account_id) {
            return None;
        }
```
with its own doc at services/.../src/state/organization_enrollment.rs:722-730 quoting the model: "This field is returned for organization member accounts, including delegated administrators. It's omitted for management accounts and accounts that aren't in an organization." — and the crate's reading of it: "whether the account is a member of one and is not its management account decides whether the member is present at all, and whether a configuration applies to the account decides which of the two values it carries."

The SAME file's hierarchy resolver for a rule/preview scope, which also excludes it when it is reached through the root — services/.../src/state/organization_enrollment.rs:391
```
        !(under_included_unit && !named_directly && hierarchy.is_management_account(account_id))
```
with its doc at :366-370 quoting the model: "And the management account is not reached THROUGH the hierarchy: 'The rule doesn't apply to the management account when the account is reached through an OU or the organization root'".

The handler that refuses the same configuration as a direct target — services/.../src/ops/put_organization_enrollment_configuration.rs:215-220
```
        let hierarchy = crate::state::OrganizationHierarchy::read(&*self.engine);
        if hierarchy.is_management_account(&target_id) {
            return Err(invalid_parameter(
                crate::state::management_account_target_message(&target_id),
            ));
        }
```

The authorization path that never honours the mode the listing reports for that account — services/.../src/state.rs:3792-3798
```
    pub fn may_initiate_in(&self, hierarchy: &OrganizationHierarchy, account_id: &str) -> bool {
        account_id == caller_account_id()
            || self
                .effective_rule_mode_for_account(hierarchy, account_id)
                .mode
                == ORGANIZATION_RULE_MODE_ANY_ALLOWED
```

Why the management account is reachable through the root at all — services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/state.rs:456-462
```
        self.children.insert(
            root_id,
            vec![ChildRef {
                id: master_account_id.clone(),
                child_type: CHILD_TYPE_ACCOUNT.to_string(),
            }],
        );
```
read into this service's hierarchy at services/.../src/state/organization_enrollment.rs:235-243 (`child.child_type == CHILD_TYPE_ACCOUNT` -> `account_parents.insert(child.id, parent_id)`).

The write to the management account the put performs through the same helper — services/.../src/state/organization_enrollment.rs:484-490
```
        for account_id in self.accounts_covered_by(hierarchy, target_id) {
            if let Some(enrollment) = self.enrollments.get_mut(&account_id) {
                if enrollment.organization_rule_mode.take().is_some() {
                    enrollment.last_updated_timestamp = Some(at);
                }
            }
        }
```
with `accounts_covered_by` (services/.../src/state/organization_enrollment.rs:642-658) filtering only on `account_id == target_id || ancestors_of(account_id).contains(target_id)` — no management-account test. That the caller's own id is a legitimate `AssociateAccounts` argument is pinned by services/.../tests/all/account_association.rs:366-372 (`"accountIds": [state::caller_account_id()]`, answered with that id under `accountIds`).

Test coverage: nothing pins the reported behaviour. core/router/tests/all/compute_optimizer_organization_enrollment_hierarchy.rs:616-684 pins the two halves this finding contradicts (the put's 400 for `target.accountId == <management account>`, and `organizationEnrollmentConfigurationStatus` omitted for the management account) and never reads the management account's `organizationRuleMode`/source afterwards. Its `INHERITED` assertions (:516, :538, :568, :584) are `ListOrganizationalUnits` NODE rows, not account rows. services/.../tests/all/organization_enrollment_configurations.rs:782-844 does read the caller's own mode and source, but runs with NO organization at all (its own comment: "the member is omitted for an account that is in no organization"), so `management_account_id` is `None` and the hierarchy is empty — the caller's rows there are `Default` and `Applied`, never `Inherited`.

## Steps to Reproduce

1. POST `/` with `X-Amz-Target: AWSOrganizationsV20161128.CreateOrganization` and body `{}` — the emulator account becomes the organization's management account and is placed directly under the new root `r-xxxx`.
2. POST `/` with `X-Amz-Target: ComputeOptimizerAutomationService.UpdateEnrollmentConfiguration` and body `{"status":"Active"}` so the caller has an enrollment entry and the service-wide gate is open.
3. POST `/` with `X-Amz-Target: ComputeOptimizerAutomationService.PutOrganizationEnrollmentConfiguration` and body `{"target":{"organizationalUnitId":"r-xxxx"},"organizationRuleMode":"NoneAllowed"}` — 200.
4. Call `ListAccounts {}` — the row for the caller (the management account) reports `organizationRuleMode: "NoneAllowed"` with `organizationRuleModeSource: {"sourceType":"Inherited","sourceTargetId":"r-xxxx"}`, i.e. an organization enrollment configuration applied to the management account.
5. Call `GetEnrollmentConfiguration {}` — the same account reports `organizationRuleMode: "NoneAllowed"` while `organizationEnrollmentConfigurationStatus` is omitted, because `organization_enrollment_configuration_status` holds that no configuration applies to a management account. Two readers of one account state opposite things.
6. Call `PutOrganizationEnrollmentConfiguration {"target":{"accountId":"<the management account id>"},"organizationRuleMode":"NoneAllowed"}` — refused 400 `InvalidParameterValueException` "An organization enrollment configuration cannot be created for the management account ...": the configuration step 3 applied to that account is one the service refuses to create for it.
7. Call `ListRecommendedActions {}`, pick an action of the caller's own account and call `StartAutomationEvent {"recommendedActionId":"<id>"}` — 200, because `may_initiate_in` short-circuits on the caller's own account, so the `NoneAllowed` the listing reports for that account is a mode the service never enforces.
8. For the state-loss half: before step 3, call `AssociateAccounts {"accountIds":["<the management account id>"],"clientToken":"t1"}` (answered 200 with that id under `accountIds`). Re-run step 3, then `ListAccounts {}` — the direct `AnyAllowed` the association wrote is gone and `lastUpdatedTimestamp` has moved; `DisassociateAccounts {"accountIds":["<the management account id>"],"clientToken":"t2"}` now reports that id as "successfully disassociated" having changed nothing.
