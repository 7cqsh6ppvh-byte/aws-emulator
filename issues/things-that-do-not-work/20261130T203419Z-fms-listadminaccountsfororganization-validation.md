Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 8a5b7165277527b672d96996e3f1339e41bae480

# ListAdminAccountsForOrganization enumerates the organization's administrators for a caller that is not the organization's management account

_Filed: 2026-11-30T20:34:19Z_
_Operation: ListAdminAccountsForOrganization | Class: validation_

> _Note: this issue was identified against the code base at commit `8a5b7165277527b672d96996e3f1339e41bae480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model states the operation "can be called only from the organization's management account". The handler's gate does not test that at all: it refuses only while the organization holds NO active Firewall Manager default-administrator association, using `management_account_administration_at`, which is just `store.active_admin_account_at(now).cloned()`. As soon as an association exists, any caller — including one that is a member of an organization managed by a different account — is served the full `AdminAccountSummary` page.

The same crate already owns the comparison the sentence asks for (`caller_organization_management_account` / `other_account_scope_refusal` in src/state/management_account.rs) and `GetAdminScope` applies it, so this is a check a sibling handler makes that this one skips, not a capability the crate lacks. Same root cause as the PutAdminAccount issue filed alongside this one; both handlers need the comparison before they read or write the organization's administration.

## Evidence

Smithy, `com.amazonaws.fms#ListAdminAccountsForOrganization` documentation (smithy_query query="doc"): "Returns a `AdminAccounts` object that lists the Firewall Manager administrators within the organization that are onboarded to Firewall Manager by AssociateAdminAccount. **This operation can be called only from the organization's management account.**"

The crate quotes the same sentence as the rule it implements — services/service-com-amazonaws-fms-awsfms-20180101/src/state/management_account.rs:10-11: "`ListAdminAccountsForOrganization` (\"This operation can be called only from the organization's management account\")".

What the handler actually tests — src/ops/list_admin_accounts_for_organization.rs:200-208:
```
        if crate::state::management_account_administration_at(&store, now).is_none() {
            drop(store);
            return Err(
                ListAdminAccountsForOrganizationErrorModeled::InvalidOperationException(
                    crate::state::management_account_only_refusal(&*self.engine),
                )
                .into(),
            );
        }
```
and src/state/management_account.rs:194-199 shows that test is `store.active_admin_account_at(now).cloned()` — the presence of an FMS administrator association, not the caller's identity. Nothing after line 208 reads the organization's management account.

The comparison exists and is used by a sibling — src/state/management_account.rs:172 `let management_account = caller_organization_management_account(engine)?;` inside `other_account_scope_refusal`, called from src/ops/get_admin_scope.rs:207-211:
```
        if let Some(refusal) =
            crate::state::other_account_scope_refusal(&*self.engine, &input.admin_account)
        {
            return Err(GetAdminScopeErrorModeled::InvalidOperationException(refusal).into());
        }
```

Test coverage: tests/all/management_account_only_calls.rs:6-12 states the rule it asserts as the refusal "while the organization holds no such administration to read or write", and its table (lines 85-96) drives the enumeration only in that unconfigured state; tests/all/admin_accounts_for_organization.rs exercises the served page with the caller as the associated administrator. No test covers a member-but-not-management caller, so the admitted path is unpinned.

## Steps to Reproduce

1. Through the Organizations emulator, make the emulated caller a MEMBER of an organization whose management account is a different account (so `caller_organization()` resolves to `member_organization` with `master_account_id != caller`).
2. Call fms AssociateAdminAccount with the caller's account, then fms PutAdminAccount to onboard one delegated administrator (so the store holds administration to enumerate).
3. Call fms ListAdminAccountsForOrganization with {}.
4. Observed: HTTP 200 with the `AdminAccounts` page listing the organization's administrators.
5. Expected per the quoted model sentence: HTTP 400 InvalidOperationException naming the caller and the organization's management account — the refusal `management_account_only_refusal` already builds and that GetAdminScope already answers in the identical state.
