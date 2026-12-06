Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9938d8454b223fd1c6a86652973c245675db9516

# DisassociateThirdPartyFirewall leaves the vendor's firewall-policy inventory in place, although the model says the vendor deletes everything associated with the account

_Filed: 2026-12-02T23:50:11Z_
_Operation: DisassociateThirdPartyFirewall | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9938d8454b223fd1c6a86652973c245675db9516`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model states what a disassociation does on the vendor side, and the handler reproduces that sentence verbatim in its own module doc. The handler then only moves the association record's status to OFFBOARDING and lets the clock settle it to OFFBOARD_COMPLETE; it never touches `third_party_firewall_policies`, the store field this crate itself describes as "The firewall policies that exist in the third-party firewall vendors' tenants". So the vendor-side objects the model says are deleted survive the call verbatim.

The survival is observable: after the disassociation settles, `ListThirdPartyFirewallFirewallPolicies` refuses with ResourceNotFoundException only because the association is gone (its gate is `record.is_onboarded()`), not because the tenant is empty. Re-designating the same vendor with `AssociateThirdPartyFirewall` — which `ThirdPartyFirewallRecord::start_onboarding` explicitly supports ("An association that was torn down is designated again from here") — brings the association back to ONBOARD_COMPLETE, and the listing then serves exactly the same FirewallPolicyId/FirewallPolicyName pairs the vendor is documented to have deleted.

The crate already has the opposite pattern for its own teardown: `delete_policy` removes "the objects Firewall Manager holds BECAUSE of the policy" alongside the policy record, selecting them from the record's own `policy_id`; the vendor's policies are keyed by vendor the same way (`third_party_firewall_policy_key_prefix`), so the records this teardown should reach are a contiguous, already-addressable range.

## Evidence

Model sentence (also reproduced in the handler's own doc):

  smithy_query(query="doc", shape="com.amazonaws.fms#DisassociateThirdPartyFirewall") ->
  "Disassociates a Firewall Manager policy administrator from a third-party firewall tenant. When you call DisassociateThirdPartyFirewall, the third-party firewall vendor deletes all of the firewalls that are associated with the account."

services/service-com-amazonaws-fms-awsfms-20180101/src/ops/disassociate_third_party_firewall.rs:62-64
  //! Disassociates a Firewall Manager policy administrator from a third-party firewall
  //! tenant. When you call DisassociateThirdPartyFirewall, the third-party firewall vendor
  //! deletes all of the firewalls that are associated with the account.

The whole write the handler makes — nothing is removed:
services/service-com-amazonaws-fms-awsfms-20180101/src/ops/disassociate_third_party_firewall.rs:198-205
  // Materialise whatever the clock already made due, then start the
  // teardown from the status that is actually current.
  record.settle(now);
  record.start_offboarding(now);
  Ok(DisassociateThirdPartyFirewallOutput {
      third_party_firewall_status: Some(record.status.clone()),
  })

What the untouched field holds:
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:1447-1457
  /// The firewall policies that exist in the third-party firewall vendors'
  /// tenants, keyed by [`third_party_firewall_policy_key`] so ONE vendor's
  /// policies are a contiguous range in id order ...

Re-designation is supported, so the stale inventory becomes reachable again:
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:862-863
  /// association that was torn down is designated again from here, which is
  /// why this resets the record rather than only its status.

The crate's sibling teardown does clean up the records held on the deleted resource's behalf:
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:2580-2585
  if delete_all_resources {
      self.policy_violations
          .retain(|_, violation| violation.policy_id != policy_id);
      self.shield_attacks
          .retain(|_, attack| attack.policy_id != policy_id);
  }

Test coverage: tests/all/third_party_firewall_firewall_policies.rs:645-673 asserts only that a READ leaves the tenant inventory untouched ("a reporting operation must not add to or remove from the tenant inventory"); no test in tests/all/third_party_firewall_association.rs or tests/all/third_party_firewall_firewall_policies.rs mentions what a disassociation does to it, so nothing pins the current behaviour.

## Steps to Reproduce

1. AssociateAdminAccount with the calling account so the administrator gate is open.
2. Seed the vendor tenant inventory the way tests/all/third_party_firewall_firewall_policies.rs does (insert ThirdPartyFirewallPolicyRecords for PALO_ALTO_NETWORKS_CLOUD_NGFW into state.third_party_firewall_policies).
3. AssociateThirdPartyFirewall { ThirdPartyFirewall: PALO_ALTO_NETWORKS_CLOUD_NGFW } and wait out crate::state::ASSOCIATION_SETTLE (400 ms) so the association reaches ONBOARD_COMPLETE.
4. ListThirdPartyFirewallFirewallPolicies { ThirdPartyFirewall: PALO_ALTO_NETWORKS_CLOUD_NGFW, MaxResults: 10 } — note the FirewallPolicyIds returned.
5. DisassociateThirdPartyFirewall { ThirdPartyFirewall: PALO_ALTO_NETWORKS_CLOUD_NGFW } and wait out ASSOCIATION_SETTLE so the status reaches OFFBOARD_COMPLETE.
6. AssociateThirdPartyFirewall for the same vendor again and wait out ASSOCIATION_SETTLE.
7. ListThirdPartyFirewallFirewallPolicies again: the same firewall policies are served, although the model says the vendor deleted all of the firewalls associated with the account when the disassociation was called.
