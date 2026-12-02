Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9938d8454b223fd1c6a86652973c245675db9516

# ThirdPartyFirewallRecord decides its transitions from the raw stored status, not from the clock-derived one crate::state says every record type must use

_Filed: 2026-12-02T23:50:11Z_
_Operation: AssociateThirdPartyFirewall | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9938d8454b223fd1c6a86652973c245675db9516`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::pending_transition_due` documents itself as the ONE place the "is the transition the clock owes due?" test lives, and states that every record type carrying a pending transition decides from it on the derived READ side as well as on the WRITE side, "so no two of them can disagree about when a transition has come due".

`ThirdPartyFirewallRecord` carries such a pair (`settles_to` / `settles_at`), but all three of its status-dependent branches read the raw `self.status` field instead of a clock-derived status: `is_onboarded()`, the idempotence guard in `start_offboarding()` and the one in `start_onboarding()`. Its sibling record type `OrganizationAdminRecord` carries the identical pair and does the opposite — it exposes `status_at(now)` and every one of its read-side and write-side branches (`is_administrator_at`, `is_leaving_at`, `start_offboarding`) decides from it.

The consequence is that a `ThirdPartyFirewallRecord` answers from a status that is stale whenever `settles_at` has passed and nobody has materialised it yet. The three present call sites hide this by calling `record.settle(now)` immediately before, so no request observes it today — but the record type offers no clock-aware accessor at all, so any fourth reader (or a reader that settles with a different instant than it decides with) silently gets the pre-transition answer: `is_onboarded()` reports a vendor tenant unreachable although `ONBOARD_COMPLETE` was already due, and `start_onboarding()` resets an association that the clock had already carried to `ONBOARD_COMPLETE`, pushing its due instant back — the very thing its own doc says a second call must not do.

## Evidence

The rule, stated once for every record type:
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:43-50
  /// The ONE place the "is the transition the clock owes due?" test lives: a
  /// transition is due from its instant onwards, so a reader at exactly that
  /// instant already sees the terminal status. Every record type that carries a
  /// pending transition — and the derived read side as well as the write side of
  /// each — decides from here, so no two of them can disagree about when a
  /// transition has come due.

The record type that breaks it — raw `self.status`, no `now` in the decision:
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:838-840
  pub fn is_onboarded(&self) -> bool {
      self.status == THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE
  }
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:848-853
  pub fn start_offboarding(&mut self, now: SystemTime) {
      if self.status == THIRD_PARTY_FIREWALL_OFFBOARDING
          || self.status == THIRD_PARTY_FIREWALL_OFFBOARD_COMPLETE
      {
          return;
      }
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:872-877
  pub fn start_onboarding(&mut self, now: SystemTime) {
      if self.status == THIRD_PARTY_FIREWALL_ONBOARDING
          || self.status == THIRD_PARTY_FIREWALL_ONBOARD_COMPLETE
      {
          return;
      }

The sibling record type with the same pending pair, deciding from the clock:
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:280-283
  pub fn status_at(&self, now: SystemTime) -> &str {
      pending_transition_due(&self.settles_to, self.settles_at, now)
          .unwrap_or(self.status.as_str())
  }
services/service-com-amazonaws-fms-awsfms-20180101/src/state.rs:349-355
  pub fn start_offboarding(&mut self, now: SystemTime) {
      let status = self.status_at(now);
      if status == ORGANIZATION_STATUS_OFFBOARDING
          || status == ORGANIZATION_STATUS_OFFBOARDING_COMPLETE
      {
          return;
      }

The three call sites that currently mask it by settling first (so the defect is in the record type, not yet in a response):
src/ops/associate_third_party_firewall.rs:198-199 (`record.settle(now); record.start_onboarding(now);`)
src/ops/disassociate_third_party_firewall.rs:200-201 (`record.settle(now); record.start_offboarding(now);`)
src/ops/list_third_party_firewall_firewall_policies.rs:230-231 (`record.settle(now); record.is_onboarded()`)

Test coverage: tests/all/pending_transition_settling.rs and tests/all/third_party_firewall_association.rs exercise the settled statuses through the handlers (which always settle first), so no test pins the raw-field reads.

## Steps to Reproduce

1. Read crate::state::pending_transition_due's doc at src/state.rs:43-50: every record type carrying a pending transition must decide from it, read side and write side alike.
2. Read ThirdPartyFirewallRecord::is_onboarded (src/state.rs:838-840), start_offboarding (848-853) and start_onboarding (872-877): all three compare the raw `self.status` field and ignore `settles_to` / `settles_at`, and the type exposes no `status_at(now)` at all.
3. Read the sibling OrganizationAdminRecord: status_at (src/state.rs:280-283) and start_offboarding (349-355) decide from the clock-derived status instead.
4. Construct a ThirdPartyFirewallRecord with status ONBOARDING and settles_at already in the past and call is_onboarded() or start_onboarding(now) without calling settle(now) first: the record answers from the superseded status — is_onboarded() is false although ONBOARD_COMPLETE was due, and start_onboarding() resets the record and pushes the due instant back.
