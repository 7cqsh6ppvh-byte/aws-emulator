Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: b54700dcd8ecaab2f88d4db80de7ff1b5b7f9f58

# AssociateAdminAccount accepts an AdminAccount that is not a member account of the organization

_Filed: 2026-11-30T21:26:41Z_
_Operation: AssociateAdminAccount | Class: validation_

> _Note: this issue was identified against the code base at commit `b54700dcd8ecaab2f88d4db80de7ff1b5b7f9f58`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssociateAdminAccountRequest$AdminAccount` is documented as having to be a member account of the caller's organization in AWS Organizations. The handler never resolves the account against any organization: after deciding whether the single administrator slot is free, it writes the caller-supplied string straight into `AdminAccountRecord.account_id` and answers 200, so an arbitrary digit string (an account that belongs to no organization, or to somebody else's) becomes the Firewall Manager default administrator.

That admission is not cosmetic: the written record is the service's whole authorization gate (`crate::state::require_administrator_at`), it is the account `GetAdminAccount` / `ListAdminAccountsForOrganization` / `ListAdminsManagingAccount` report, it seeds the organization roster `ComAmazonawsFmsAwsfms20180101State::member_accounts` derives, and through that roster it decides which accounts a policy applies to and which accounts' resources `BatchAssociateResource` will accept. So a single unchecked account id unlocks the service and is then echoed back as organization state.

The crate is not missing the machinery for the check. A sibling handler already refuses an account that is not in the organization, and `crate::state::management_account.rs` already reads the caller's organization out of the AWS Organizations service's own store through the shared engine. `member_accounts`' own doc quotes the very sentence `AssociateAdminAccount` states and then ASSUMES it holds ("what it DOES hold is every account id its own control plane was told about") instead of anyone having verified it — the check the quoted sentence calls for exists nowhere.

## Evidence

Smithy (smithy_query doc, shape=com.amazonaws.fms#AssociateAdminAccountRequest, member=AdminAccount):
  "The Amazon Web Services account ID to associate with Firewall Manager as the Firewall Manager default administrator account. This account must be a member account of the organization in Organizations whose resources you want to protect."
and the operation's own doc (smithy_query doc, shape=com.amazonaws.fms#AssociateAdminAccount) repeats it:
  "This account must be a member account of the organization in Organizations whose resources you want to protect."

Handler — nothing resolves the account; it is stored verbatim:
  services/service-com-amazonaws-fms-awsfms-20180101/src/ops/associate_admin_account.rs:286-295
    "None => {
         store.admin_account = Some(crate::state::AdminAccountRecord {
             account_id: input.admin_account.clone(),
             role_status: crate::state::ROLE_STATUS_READY.to_string(),
             associated_at: now,
             removal_due: None,
         });
         Ok(AssociateAdminAccountOutput)
     }"
The only other arms of that `match` (associate_admin_account.rs:251-285) decide on the slot's current occupant (`existing == input.admin_account`, `removal_pending()`); no arm looks the requested account up anywhere.

Sibling in THIS crate that does make exactly this check, for the same class of documented sentence:
  services/service-com-amazonaws-fms-awsfms-20180101/src/ops/list_discovered_resources.rs:246-266
    "// \"The account must be a member of your organization\" — the OTHER half of
     // the same sentence pair of `MemberAccountIds`' documentation. ...
     if !accounts.contains(account) {
         return Err(ListDiscoveredResourcesErrorModeled::InvalidInputException(
             InvalidInputException { message: Some(format!(
                 \"MemberAccountIds names account {account}, which is not a member of your organization\")) },
         ).into());
     }"

The cross-service read into Organizations the crate already performs:
  services/service-com-amazonaws-fms-awsfms-20180101/src/state/management_account.rs:87-98
    "pub fn caller_organization_management_account<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<String> {
         let state = ::service_com_amazonaws_organizations_awsorganizationsv20161128::state::service_state(engine)?;
         let store = state.lock();
         store.caller_organization().map(|organization| organization.master_account_id.clone())
     }"

The crate quoting the rule and then assuming it rather than enforcing it:
  services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:1884-1890
    "/// Firewall Manager learns its organization's accounts from Organizations,
     /// which this emulator does not stand in for; what it DOES hold is every
     /// account id its own control plane was told about:
     ///
     /// * the associated administrator account — `AssociateAdminAccount`
     ///   documents that it \"must be a member account of the organization in
     ///   Organizations whose resources you want to protect\";"

Test coverage today: services/service-com-amazonaws-fms-awsfms-20180101/tests/all/admin_account_disassociation.rs, admin_disassociation_first_in_last_out.rs and admin_slot_write_clock_reading.rs exercise the slot's occupancy and clock handling; none of them asserts anything about whether the associated account belongs to an organization, so no existing test pins the current acceptance.

## Steps to Reproduce

1. Boot the emulator fresh, with the AWS Organizations control plane mounted and the calling account a member of an organization (the membership state the fixed issue 20261125T155531Z established).
2. Call fms AssociateAdminAccount with AdminAccount set to a well-formed 12-digit account id that belongs to no organization the caller can see (e.g. "000000000001").
3. Observe HTTP 200 and an empty body: the arbitrary account is now the Firewall Manager default administrator, although AssociateAdminAccountRequest$AdminAccount's documentation says the account "must be a member account of the organization in Organizations whose resources you want to protect".
4. Call fms GetAdminAccount: it reports AdminAccount="000000000001" with RoleStatus="READY".
5. Call fms ListPolicies (or any administrator-gated operation): the gate now passes, because crate::state::require_administrator_at only asks whether that record exists.
6. Contrast with the sibling check the crate already implements: call fms ListDiscoveredResources with MemberAccountIds=["000000000002"] and any ResourceType — it answers InvalidInputException "MemberAccountIds names account 000000000002, which is not a member of your organization" (src/ops/list_discovered_resources.rs:256-266), the refusal AssociateAdminAccount never makes for the same class of documented requirement.
