Issue-Severity: HIGH
Issue-Gap-Class: validation
Issue-Commit: 8a5b7165277527b672d96996e3f1339e41bae480

# PutAdminAccount never compares the caller to the organization's management account, so a member account that does not manage the organization can create administrators

_Filed: 2026-11-30T20:34:19Z_
_Operation: PutAdminAccount | Class: validation_

> _Note: this issue was identified against the code base at commit `8a5b7165277527b672d96996e3f1339e41bae480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model states that only the organization's management account may call PutAdminAccount. The handler's gate does NOT test that: it only asks whether the organization holds an active Firewall Manager default-administrator association (`crate::state::management_account_administration_at`, which is literally `store.active_admin_account_at(now).cloned()`). Once any association exists, a caller that is a member of an organization managed by a DIFFERENT account is admitted and writes an `OrganizationAdminRecord` (new administrator, or a scope update, or a re-onboarding that supersedes a pending removal).

The comparison the model asks for is already implemented in the SAME module and already used by a sibling handler: `other_account_scope_refusal` reads the organization's management account from the Organizations store through `caller_organization_management_account` and refuses with the modelled `InvalidOperationException` when the caller is neither that account nor the subject of its own request — and `GetAdminScope` calls it. `PutAdminAccount` (the WRITE side of exactly the same administration) calls only the association test, so the read of one account's scope is reserved to the management account while the write of every account's scope is not.

The state is reachable: the Organizations crate records per-caller membership (`caller_organization()` falls back to `self.member_organization`, written by `join_member_organization`), so the emulated caller can be a member of an organization whose `master_account_id` is another account.

## Evidence

Smithy, `com.amazonaws.fms#PutAdminAccount` documentation (smithy_query query="doc"): "Creates or updates an Firewall Manager administrator account. ... **Only the organization's management account can create an Firewall Manager administrator account.**"

The crate quotes that same sentence as the rule it is implementing — services/service-com-amazonaws-fms-awsfms-20180101/src/state/management_account.rs:11-13: "`PutAdminAccount` (\"Only the organization's management account can create an Firewall Manager administrator account\")."

What the handler actually tests — services/service-com-amazonaws-fms-awsfms-20180101/src/ops/put_admin_account.rs:265-273:
```
        let Some(default_admin) = crate::state::management_account_administration_at(&store, now)
        else {
            drop(store);
            return Err(PutAdminAccountErrorModeled::InvalidOperationException(
                crate::state::management_account_only_refusal(&*self.engine),
            )
            .into());
        };
```
and that test is only "is there an FMS administrator association?" — src/state/management_account.rs:194-199:
```
pub fn management_account_administration_at(
    store: &ComAmazonawsFmsAwsfms20180101State,
    now: SystemTime,
) -> Option<AdminAccountRecord> {
    store.active_admin_account_at(now).cloned()
}
```
No line after put_admin_account.rs:273 reads the organization's management account; the only other refusals are `input.admin_account == default_admin` (line 278) and `admin_scope_error` (line 292).

The sibling that DOES make the comparison — src/state/management_account.rs:164-177:
```
pub fn other_account_scope_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    admin_account: &str,
) -> Option<InvalidOperationException> {
    let caller = ::engine::emulator_account_id();
    if admin_account == caller {
        return None;
    }
    let management_account = caller_organization_management_account(engine)?;
    if management_account == caller {
        return None;
    }
    Some(not_management_account(caller, &management_account))
}
```
called by src/ops/get_admin_scope.rs:207-211.

The member-but-not-management state is reachable — services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/state.rs:604-610:
```
    pub fn caller_organization(&self) -> Option<&OrganizationRecord> {
        let caller = ::engine::emulator_account_id();
        self.organization
            .as_ref()
            .filter(|_| self.accounts.contains_key(caller))
            .or(self.member_organization.as_ref())
    }
```

Test coverage: tests/all/management_account_only_calls.rs pins only the unconfigured case — its own doc at lines 6-12 states the rule it asserts as "...is refused, **while the organization holds no such administration to read or write**". No test exercises a caller that is a member of an organization it does not manage, so nothing pins the admitted path.

## Steps to Reproduce

1. Through the Organizations emulator, make the emulated caller a MEMBER of an organization whose management account is a different 12-digit account (the `member_organization` slot written by `join_member_organization`), so `DescribeOrganization` reports `MasterAccountId != caller`.
2. Call fms AssociateAdminAccount with the caller's account id, so the organization holds an active Firewall Manager administrator association.
3. Call fms PutAdminAccount with {"AdminAccount": "123456789012", "AdminScope": {"AccountScope": {"AllAccountsEnabled": true}}}.
4. Observed: HTTP 200 and the administrator is persisted (a following ListAdminAccountsForOrganization / GetAdminScope reports it).
5. Expected per the quoted model sentence and per the refusal the crate already builds for GetAdminScope: HTTP 400 InvalidOperationException, "<caller> is not the management account of the Organization but is attempting to perform an action that only the Organization management account can perform. The Organization management account is <MasterAccountId>".
6. Contrast, same state: fms GetAdminScope {"AdminAccount": "123456789012"} IS refused with that InvalidOperationException, which is the inconsistency.
