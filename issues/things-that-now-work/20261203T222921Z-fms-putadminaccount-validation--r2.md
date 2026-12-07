Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 0f6156d6e73782314f4c20ef5e88803e073cfc09

# PutAdminAccount accepts an AdminAccount that is no member of the organization, and the store then counts it as one

_Filed: 2026-12-03T22:29:21Z_
_Operation: PutAdminAccount | Class: validation_

> _Note: this issue was identified against the code base at commit `0f6156d6e73782314f4c20ef5e88803e073cfc09`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`PutAdminAccountRequest$AdminAccount` is documented as having to be a member of the organization that `AssociateAdminAccount` onboarded. The handler makes five decisions before it writes — the management-account caller gate, the "organization is onboarded" gate, the "not the default administrator" refusal, `admin_scope_error`, and the administrator-count bound — and NONE of them resolves `input.admin_account` against any organization's membership: the caller's string is inserted into `organization_admins` verbatim and the call answers 200.

That admission does not stop at the administrator record. `ComAmazonawsFmsAwsfms20180101State::member_accounts` extends the organisation roster with `organization_admins.keys()` on the explicit ASSUMPTION that the documented precondition held ("so the store was told about it as a member of the organization"), so one unchecked id becomes organisation state everywhere that roster is read:

* `ListMemberAccounts` reports it as a member account;
* `policy_scope_accounts`' "all accounts" (the `IncludeMap`-absent case) includes it, so every compliance/protection surface reports about it;
* `organization_accounts` includes it, so `ListDiscoveredResources` stops answering it with the modelled `InvalidInputException` "…which is not a member of your organization" that the sibling handler makes for exactly this class of documented sentence, and answers a 200 empty page instead;
* `arn_in_accounts` then accepts resource ARNs whose account field is that id, so `BatchAssociateResource` can no longer report `NOT_VALID_ACCOUNT_ID` for it.

The crate is not missing the machinery: `crate::state::management_account.rs` already reads the caller's organization out of the AWS Organizations service's own store through the shared engine, and that store holds `accounts` — "Every account that is a member of the organization, keyed by its 12-digit id" — so the resolution the sentence calls for is available at the point the handler decides.

This is NOT the gap the fixed issue `20261130T203419Z-fms-putadminaccount-validation` closed: that one compares the CALLER to the organization's management account (`management_account_only_caller_refusal`, which this handler now does take). This one is about the account the PAYLOAD names, which is still never resolved. It is also not the open `20261130T212641Z-fms-associateadminaccount-validation`: that is a different operation, a different member and a different stored record (`admin_account`, the single default-administrator slot) — this one is `organization_admins`, the delegated administrators `PutAdminAccount` writes.

## Evidence

Smithy, `smithy_query(query="doc", shape="com.amazonaws.fms#PutAdminAccountRequest", member="AdminAccount")`:
  "The Amazon Web Services account ID to add as an Firewall Manager administrator account. The account must be a member of the organization that was onboarded to Firewall Manager by AssociateAdminAccount."
and the operation's own doc, `smithy_query(query="doc", shape="com.amazonaws.fms#PutAdminAccount")`:
  "Creates or updates an Firewall Manager administrator account. The account must be a member of the organization that was onboarded to Firewall Manager by AssociateAdminAccount."

The handler — the account is used only as a map key; nothing resolves it. `services/service-com-amazonaws-fms-awsfms-20180101/src/ops/put_admin_account.rs:348-383`:
```
        match store.organization_admins.get_mut(&input.admin_account) {
            Some(existing) if existing.is_leaving_at(now) => {
                existing.start_onboarding(input.admin_scope.clone().unwrap_or_default(), now);
            }
            Some(existing) => { ... }
            // CREATE: record the account and start the onboarding the clock
            // completes.
            None => {
                store.organization_admins.insert(
                    input.admin_account.clone(),
                    crate::state::OrganizationAdminRecord::onboarding(
                        &input.admin_account,
                        input.admin_scope.clone().unwrap_or_default(),
                        now,
                    ),
                );
            }
        }
        Ok(PutAdminAccountOutput)
```
The only checks ahead of it are `put_admin_account.rs:267-270` (caller is the management account), `:278-285` (the organization is onboarded), `:291-301` (`input.admin_account == default_admin`), `:305-316` (`admin_scope_error`) and `:337-347` (`MAX_ADMIN_ACCOUNTS`) — none of them a membership resolution.

The store ASSUMING the rule instead of anyone enforcing it, `services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:1917-1922`:
```
        // Every account `PutAdminAccount` onboarded as an administrator: that
        // operation documents that the account "must be a member of the
        // organization that was onboarded to Firewall Manager by
        // AssociateAdminAccount", so the store was told about it as a member of
        // the organization.
        accounts.extend(self.organization_admins.keys().cloned());
```
and that roster being what the batch/discovery surfaces weigh accounts against, `state.rs:3600-3608`:
```
pub fn organization_accounts(
    store: &ComAmazonawsFmsAwsfms20180101State,
    discoverable: BTreeSet<String>,
    now: SystemTime,
) -> BTreeSet<String> {
    let mut accounts = store.member_accounts(now);
    accounts.extend(discoverable);
    accounts
}
```

The sibling in THIS crate that DOES make the check, for the same class of documented sentence — `services/service-com-amazonaws-fms-awsfms-20180101/src/ops/list_discovered_resources.rs:246-266`:
```
        // "The account must be a member of your organization" — the OTHER half of
        // the same sentence pair of `MemberAccountIds`' documentation. ...
        if !accounts.contains(account) {
            return Err(ListDiscoveredResourcesErrorModeled::InvalidInputException(
                InvalidInputException {
                    message: Some(format!(
                        "MemberAccountIds names account {account}, which is not a member of your \
                         organization"
                    )),
                },
            )
            .into());
        }
```

The cross-service read the crate already performs, `services/service-com-amazonaws-fms-awsfms-20180101/src/state/management_account.rs:97-108`:
```
pub fn caller_organization_management_account<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<String> {
    let state =
        ::service_com_amazonaws_organizations_awsorganizationsv20161128::state::service_state(
            engine,
        )?;
    let store = state.lock();
    store
        .caller_organization()
        .map(|organization| organization.master_account_id.clone())
}
```
and the membership that store holds, `services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/state.rs:79-81`:
```
    /// Every account that is a member of the organization, keyed by its 12-digit id.
    /// Seeded with the management account when the organization is created.
    pub accounts: BTreeMap<String, AccountRecord>,
```

Test coverage today: `services/service-com-amazonaws-fms-awsfms-20180101/tests/all/admin_account_scopes.rs:324-345` onboards an arbitrary account id and asserts only that the write is accepted; no suite asserts anything about the named account's organization membership. One existing row PINS the opposite of the model sentence and will have to change with the fix — `tests/all/discovered_resources.rs:1137-1152` and `:1168`:
```
    // Rows differ in HOW the account became one of the organisation's and in the
    // length of the account id ...
    let onboarded = "100000000001";
    ... call(&router, "PutAdminAccount", &json!({ "AdminAccount": onboarded })) ...
        "PutAdminAccount must onboard {onboarded}, got {status} with {body}"
    ...
        ("an account PutAdminAccount onboarded", onboarded),
```
That row's stated reason treats a `PutAdminAccount` call as one of the ways "the account became one of the organisation's", which inverts the quoted sentence: membership is the PRECONDITION of the call, not its consequence.

## Steps to Reproduce

1. Boot the emulator with the AWS Organizations control plane mounted and the calling account a member of an organization it manages (the state `caller_organization()` reports).
2. POST fms AssociateAdminAccount {"AdminAccount": "<emulator account>"} to onboard the organization to Firewall Manager.
3. POST fms PutAdminAccount {"AdminAccount": "100000000001"} — a well-formed account id that the Organizations store holds no `accounts` entry for. Observed: HTTP 200 with an empty body. Expected per PutAdminAccountRequest$AdminAccount ("The account must be a member of the organization that was onboarded to Firewall Manager by AssociateAdminAccount"): a refusal, the way the sibling ListDiscoveredResources refuses a MemberAccountIds entry that is not a member of the organization.
4. POST fms ListMemberAccounts {}: 100000000001 is now reported as a member account of the organization.
5. POST fms ListDiscoveredResources {"MemberAccountIds": ["100000000001"], "ResourceType": "AWS::EC2::Instance"}. Observed: HTTP 200 with an empty page — the "which is not a member of your organization" InvalidInputException the same handler answers for any other non-member no longer applies, because the unchecked PutAdminAccount write put the id into the roster.
6. POST fms BatchAssociateResource with an Items entry whose ARN carries account 100000000001 (and a resource set whose ResourceTypeList names the type): the item is no longer reported with FailedItem reason NOT_VALID_ACCOUNT_ID.
