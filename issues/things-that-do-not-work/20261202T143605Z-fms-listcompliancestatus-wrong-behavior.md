Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3b5375cf793f9cace174e0dce96299ae576d2d1b

# A delegated administrator's AccountScope governs nothing: the policy-scope resolution never consults it, although the crate's own helper for it is documented as "whether an administrator may apply policies to account_id"

_Filed: 2026-12-02T14:36:05Z_
_Operation: ListComplianceStatus | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3b5375cf793f9cace174e0dce96299ae576d2d1b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AdminScope` has four halves. Two of them — `PolicyTypeScope` and `RegionScope` — are read on every policy and resource-set surface through `governing_admin_scope` (`policy_status`, `resource_set_status`, and the mutation refusals derived from them). The `AccountScope` half is persisted by `PutAdminAccount` and reported back by `GetAdminScope`, but it governs NOTHING about a policy: the crate's resolution of which accounts a policy applies to — `ComAmazonawsFmsAwsfms20180101State::policy_scope_accounts`, the one set `ListComplianceStatus` pages over and `policy_applies_to_account` (so `GetComplianceDetail`, `GetViolationDetails` and `GetProtectionStatus`) resolves a named member account against — reads only the policy's own `IncludeMap` / `ExcludeMap` and the organization roster. It never intersects that set with the `AccountScope` of the administrative scope in force.

The crate already holds the rule it is missing. `crate::state::admin_scope_manages_account` implements `AccountScope`'s documented reading and its own doc comment states what it answers: "Whether an administrator holding `scope` may apply policies to `account_id`" — "in one place so no reader re-derives it". Yet its ONLY caller in the whole crate is `managing_admin_accounts`, which answers a different question (which administrators manage the CALLING account, for `ListAdminsManagingAccount`). No policy path calls it, on the read side or the write side: `PutPolicy` accepts an `IncludeMap` naming accounts the governing administrator's `AccountScope` excludes, stores the policy, and reports it `ACTIVE`; `ListComplianceStatus` then reports a `PolicyComplianceStatus` entry for each of those accounts, and the three `(PolicyId, member account)` readers answer 200 for them.

This is the same shape of defect as the already-fixed "ResourceSetStatus is a hardcoded ACTIVE, never derived from the administrator's Region scope the way PolicyStatus is" — one half of `AdminScope` left without effect while its siblings are honoured — and it is the account half's turn.

## Evidence

The crate's own helper, and the reading it says it owns — services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:2941-2950:

```
/// Whether an administrator holding `scope` may apply policies to
/// `account_id`.
///
/// This is `AccountScope`'s own documented reading, in one place so no reader
/// re-derives it: `AllAccountsEnabled` covers every account in the
/// organization; otherwise the listed `Accounts` are the accounts covered, or —
/// when `ExcludeSpecifiedAccounts` is set — the accounts NOT covered. An
/// administrator whose scope configures no `AccountScope` at all has been
/// granted no account, so it covers none.
pub fn admin_scope_manages_account(scope: &AdminScope, account_id: &str) -> bool {
```

Its ONLY call site in the crate, answering a different question — state.rs:1869-1877 (inside `managing_admin_accounts`, which `ListAdminsManagingAccount` reports from):

```
        accounts.extend(
            self.organization_admins
                .values()
                .filter(|admin| {
                    admin.status_at(now) == ORGANIZATION_STATUS_ONBOARDING_COMPLETE
                        && admin_scope_manages_account(&admin.admin_scope, caller)
                })
                .map(|admin| admin.account_id.clone()),
        );
```

The other side — the policy-scope resolution, which consults no administrative scope at all, state.rs:1992-2003 (`policy_scope_accounts`):

```
        let included = policy
            .include_map
            .as_ref()
            .is_some_and(|map| map.values().any(|ids| !ids.is_empty()));
        if included {
            return scoped_accounts(policy.include_map.as_ref());
        }
        let excluded = scoped_accounts(policy.exclude_map.as_ref());
        self.member_accounts(now)
            .into_iter()
            .filter(|account| !excluded.contains(account))
            .collect()
```

and state.rs:2019-2026 (`policy_applies_to_account`), which delegates to it:

```
    pub fn policy_applies_to_account(
        &self,
        policy: &Policy,
        account: &str,
        now: SystemTime,
    ) -> bool {
        self.policy_scope_accounts(policy, now).contains(account)
    }
```

The two sibling halves of the SAME `AdminScope` that ARE consulted, state.rs:2096-2098 (`policy_status`) and state.rs:2139 (`resource_set_status`):

```
        let security_service_type = record.policy.security_service_policy_data.r#type.as_str();
        if admin_scope_manages_policy_type(scope, security_service_type)
            && admin_scope_manages_region(scope, &record.region)
```
```
        if admin_scope_manages_region(scope, &record.region) {
```

`grep -n 'admin_scope_manages_account' src/` over the whole crate returns exactly the definition (state.rs:2950), its doc reference (state.rs:1853, 2980) and the one call at state.rs:1874 — no policy or compliance path.

The handler that serves the un-narrowed set, services/service-com-amazonaws-fms-awsfms-20180101/src/ops/list_compliance_status.rs:226:

```
        let scope = store.policy_scope_accounts(&policy.policy, now);
```

The model text the helper's doc is quoting — `smithy_query(query="shape", shape="com.amazonaws.fms#AccountScope")`:

* `AccountScope` (the shape): "Configures the accounts within the administrator's Organizations organization that the specified Firewall Manager administrator can apply policies to."
* `AccountScope$Accounts`: "The list of accounts within the organization that the specified Firewall Manager administrator either can or cannot apply policies to, based on the value of `ExcludeSpecifiedAccounts`. If `ExcludeSpecifiedAccounts` is set to `true`, then the Firewall Manager administrator can apply policies to all members of the organization except for the accounts in this list. If `ExcludeSpecifiedAccounts` is set to `false`, then the Firewall Manager administrator can only apply policies to the accounts in this list."

Test coverage: NOTHING pins the current behaviour. Every policy/resource-set scope suite deliberately grants the whole account scope, so a narrowed one is never exercised against a policy — tests/all/policy_status_derivation.rs:222-231:

```
/// An `AdminScope` with every member the service validates present: the account
/// scope a delegated administrator needs, plus the policy-type and Region
/// scopes under test.
pub(crate) fn admin_scope(policy_type_scope: Value, region_scope: Value) -> Value {
    json!({
        "AccountScope": { "AllAccountsEnabled": true },
        "PolicyTypeScope": policy_type_scope,
        "RegionScope": region_scope,
    })
}
```

and the suite that DOES vary `AccountScope` asserts only the `ListAdminsManagingAccount` consumer — tests/all/admin_account_scopes.rs:761-765:

```
/// An onboarded administrator manages the calling account exactly when its
/// `AccountScope` covers that account, which is what
/// `ListAdminsManagingAccount` reports beside the default administrator.
#[tokio::test]
async fn an_administrator_manages_the_caller_exactly_when_its_account_scope_covers_it() {
```

tests/all/member_account_policy_scope.rs:12-18 states the rule it pins as the policy's OWN scope only ("resolves that account against the accounts the policy applies to"), so no test states a reason for leaving the administrator's `AccountScope` out.

## Steps to Reproduce

1. Mount the emulator and call `AssociateAdminAccount` with an `AdminAccount` other than the account the emulator presents, so the calling account is free to be onboarded as a DELEGATED administrator.
2. Call `PutAdminAccount` with `AdminAccount` = the calling account and `AdminScope` = `{"AccountScope": {"Accounts": ["111111111111"]}, "RegionScope": {"AllRegionsEnabled": true}, "PolicyTypeScope": {"AllPolicyTypesEnabled": true}}` — i.e. an administrator that, per `AccountScope$Accounts`, "can only apply policies to the accounts in this list".
3. Wait out `crate::state::ADMIN_ONBOARDING_SPAN` (500 ms) so the scope is IN FORCE (`governing_admin_scope` answers it, which the sibling status derivations already honour).
4. Call `PutPolicy` with a `SHIELD_ADVANCED` policy whose `IncludeMap` is `{"ACCOUNT": ["222222222222"]}` — an account the administrator's `AccountScope` excludes. Observe HTTP 200 and `Policy.PolicyStatus` = `ACTIVE`.
5. Call `ListComplianceStatus` for that `PolicyId`. Observe a `PolicyComplianceStatus` entry for `222222222222`, an account this administrator may not apply policies to; `GetComplianceDetail`, `GetViolationDetails` and `GetProtectionStatus` answer 200 for the same pair instead of the modelled `ResourceNotFoundException` they answer for an account outside the policy's scope.
6. Repeat step 4 with NO `IncludeMap` at all: `policy_scope_accounts` returns the whole `member_accounts` roster, again with no reference to the administrator's `AccountScope`.
7. Contrast with `ListAdminsManagingAccount` in the same run: it DOES put the very same `AdminScope` through `admin_scope_manages_account`, so the one crate answers the question "does this scope cover this account?" on one surface and ignores it on every policy surface.
