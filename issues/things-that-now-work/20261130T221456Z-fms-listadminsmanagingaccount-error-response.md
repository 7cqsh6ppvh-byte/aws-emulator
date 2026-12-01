Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: c62f9c0b22b8b78168a6f26b49bbc13c129df408

# ListAdminsManagingAccount judges the NextToken before it resolves the managing administrators, so the "no administrator manages me" not-found is masked by an InvalidInputException

_Filed: 2026-11-30T22:14:56Z_
_Operation: ListAdminsManagingAccount | Class: error-response_

> _Note: this issue was identified against the code base at commit `c62f9c0b22b8b78168a6f26b49bbc13c129df408`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListAdminsManagingAccount` is the only paginated handler in this crate that decodes and refuses the `NextToken` BEFORE it touches the store. Its own comment states that the empty-collection case must be distinguishable as the modelled `ResourceNotFoundException` — "a caller probing whether it is managed has to be able to tell the two apart" — but because the token is judged first, a caller that no administrator manages AND that replays a token this operation did not mint (one minted for `ListMemberAccounts` / `ListAdminAccountsForOrganization`, a bare account id, or any stale token) is answered `InvalidInputException` about the request shape instead of the modelled not-found. The distinguishing answer the handler promises is therefore unreachable on exactly the path a client retrying a saved cursor takes.

Every sibling listing in this crate does the opposite and says why: the resource-resolution/gate refusal is decided first, so a token the service never minted cannot turn that refusal into a request-shape complaint. `ListMemberAccounts` spells that rule out in a comment; `ListComplianceStatus`, `ListResourceSetResources` and `GetProtectionStatus` each resolve their identifier (and answer `ResourceNotFoundException`) above the token decode. Only `ListAdminsManagingAccount` inverts the order.

The fix is to move the `NextToken` decode below the store lock and below the `admins.is_empty()` refusal, so the handler orders its two refusals the way the rest of the crate orders them; the answers for every case the tests already drive (a managed caller with a foreign token, and an unmanaged caller with no token) stay exactly as they are.

## Evidence

The inverted order inside the handler — services/service-com-amazonaws-fms-awsfms-20180101/src/ops/list_admins_managing_account.rs:169-189 decodes and refuses the token first:
```
        let start = match input.next_token.as_deref() {
            Some(token) => match crate::state::decode_account_page_token(
                crate::state::ADMINS_MANAGING_ACCOUNT_PAGE,
                token,
            ) {
                Some(start) => Some(start),
                None => {
                    return Err(ListAdminsManagingAccountErrorModeled::InvalidInputException(
                        InvalidInputException {
                            message: Some(
                                "NextToken is not a pagination token issued by \
                                 ListAdminsManagingAccount"
                                    .to_string(),
                            ),
                        },
                    )
                    .into());
                }
            },
            None => None,
        };
```
and only afterwards, at src/ops/list_admins_managing_account.rs:191-202, resolves the collection and states the rule the ordering breaks:
```
        let store = state.lock();
        let admins = store.managing_admin_accounts(::std::time::SystemTime::now());
        // No administrator manages the caller: there is no resource to enumerate
        // at all, which is the modelled not-found and NOT an empty page — a
        // caller probing whether it is managed has to be able to tell the two
        // apart.
        if admins.is_empty() {
            return Err(ListAdminsManagingAccountErrorModeled::ResourceNotFoundException(
                crate::state::resource_not_found(),
            )
            .into());
        }
```

The sibling account-keyed listing states the opposite discipline — src/ops/list_member_accounts.rs:172-181:
```
        // Authorization first: a caller that is not entitled to an
        // organisation-scoped call is refused identically whatever it sent, so a
        // token this service never minted cannot turn the refusal into a
        // request-shape complaint.
        crate::state::require_administrator_at(
```
followed by the token decode at src/ops/list_member_accounts.rs:192-205.

The other narrowed listings resolve their resource (not-found) above the token decode too:
* src/ops/list_compliance_status.rs:185-192 — `let Some(policy) = store.policies.get(&input.policy_id) else { return Err(...ResourceNotFoundException...) };` with the token decode at 204-220;
* src/ops/list_resource_set_resources.rs:207-219 — `let Some((set_id, record)) = crate::state::resolve_resource_set_id(...) else { return Err(...ResourceNotFoundException...) };` with the token decode at 229-249;
* src/ops/get_protection_status.rs:220-225 and 258-267 — the policy and the member-account not-founds, with the token decode at 287-312.

Test coverage: nothing pins the current order. tests/all/tagging_and_managing_admins.rs:563-571 drives the not-found only with NO NextToken, and the six foreign-token rows at tests/all/tagging_and_managing_admins.rs:657-691 are driven only AFTER `AssociateAdminAccount` has been called (lines 573-583), i.e. only while an administrator does manage the caller. tests/all/account_page_token_scoping.rs:136-173 likewise seeds a full-scope administrator before any token row runs. So the (no managing administrator + foreign token) combination is untested, and moving the decode below the not-found leaves every existing assertion unchanged.

## Steps to Reproduce

1. Start a fresh fms emulator and make NO AssociateAdminAccount / PutAdminAccount call, so no administrator manages the caller.
2. Call ListAdminsManagingAccount with an empty body: observed 400 ResourceNotFoundException, which is the answer the handler's comment says identifies "no administrator manages the caller".
3. Call ListAdminsManagingAccount with {"NextToken": "<hex of any foreign value, e.g. state::encode_account_page_token(state::MEMBER_ACCOUNTS_PAGE, \"123456789012\")>"} against the same fresh emulator.
4. Observed: 400 InvalidInputException "NextToken is not a pagination token issued by ListAdminsManagingAccount" — the caller is told its request shape is wrong and learns nothing about whether it is managed.
5. Expected, per the handler's own comment at list_admins_managing_account.rs:193-196 and the order every sibling listing uses (list_member_accounts.rs:172-181, list_compliance_status.rs:185-192, list_resource_set_resources.rs:207-219, get_protection_status.rs:220-225): 400 ResourceNotFoundException, the same answer the tokenless call gives, because the collection the token would be a boundary of does not exist.
6. Contrast on the same emulator after AssociateAdminAccount: the foreign token is correctly InvalidInputException (pinned by tests/all/tagging_and_managing_admins.rs:677-691), which is the behaviour that must stay unchanged.
