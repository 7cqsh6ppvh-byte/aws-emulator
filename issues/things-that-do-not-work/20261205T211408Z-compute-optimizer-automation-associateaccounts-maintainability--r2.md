Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 63c00c40f55f6f1d4bfb6f6acf3c90373f49be47

# State the "Automation is enabled for this account" write once: the association path re-assembles what enable_automation already is

_Filed: 2026-12-05T21:14:08Z_
_Operation: AssociateAccounts | Class: maintainability_

> _Note: this issue was identified against the code base at commit `63c00c40f55f6f1d4bfb6f6acf3c90373f49be47`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/state/automation_enablement.rs` exists to hold the write that enabling Automation for one account CONSISTS OF, and says so: the two facts (the enrolled status with its `statusReason` dropped, and the account's recommended-action inventory) are "written in ONE place here". `PutOrganizationEnrollmentConfiguration` and `UpdateEnrollmentConfiguration` both go through it. `AssociateAccounts` does not: `associate_account` re-implements the status half (same compare-then-set, same `status_reason` drop, same stamp-only-if-changed rule) and the handler re-implements the inventory half inline. So the same rule lives twice in this crate's own code and the two copies can drift — a change to what "enabled" means (another field, another stamp rule) applied in `enable_automation` would silently not reach the association path, which is precisely the drift the module was created to prevent.

The inline copy also leaves a vacuous branch behind: the handler guards the inventory call with `if guard.is_enrolled(account_id)`, but `associate_account` has just set that account's status to `ENROLLED_STATUS` on the line above, so the condition is always true.

The fix is confined to the crate's own internals — have `associate_account` perform the enabling write through `enable_automation` and add only the `AnyAllowed` organization rule mode that is the association's own fact, and drop the handler's inline inventory call. Every response member and every existing test stays exactly as it is: the stored status, the dropped reason, the stamp-only-if-changed rule, the idempotence of re-association and the inventory recorded are the same values by construction.

## Evidence

The stated single home:

- `services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state/automation_enablement.rs:15-18`: "What \"enabled\" IS has to be the same fact in all three, so it is written in ONE place here: the account's enrollment reports the enrolled [`ENROLLED_STATUS`], and the recommended actions the analysis that enrollment starts produces are recorded for it."
- same file:62-77 — `pub fn enable_automation(&mut self, account_id: &str, at: DateTime) -> bool { let enrollment = self.enrollments.entry(account_id.to_string()).or_default(); let mut changed = false; if enrollment.status != ENROLLED_STATUS { enrollment.status = ENROLLED_STATUS.to_string(); changed = true; } if enrollment.status_reason.is_some() { enrollment.status_reason = None; changed = true; } if changed { enrollment.last_updated_timestamp = Some(at); } self.ensure_recommended_action_inventory(account_id); changed }`

The second copy of the same rule:

- `src/state.rs:3970-3988` — `pub fn associate_account(&mut self, account_id: &str, at: DateTime) -> bool { let enrollment = self.enrollments.entry(account_id.to_string()).or_default(); let mut changed = false; if enrollment.status != ENROLLED_STATUS { enrollment.status = ENROLLED_STATUS.to_string(); enrollment.status_reason = None; changed = true; } … if changed { enrollment.last_updated_timestamp = Some(at); } changed }` — the status half again, with no inventory.
- `src/ops/associate_accounts.rs:289-302` — `let associated_at = crate::state::now(); for account_id in &requested { guard.associate_account(account_id, associated_at); … if guard.is_enrolled(account_id) { guard.ensure_recommended_action_inventory(account_id); } }` — the inventory half, inline, behind a condition `associate_account` has just made unconditionally true.

The module itself records the split rather than resolving it (`automation_enablement.rs:23-26`): "The association path reaches the same two facts through … associate_account".

Tests that cover both copies and must stay unchanged: `tests/all/account_association.rs::an_association_enables_the_feature_from_every_prior_status`, `tests/all/recommended_action_inventory.rs::an_associated_member_account_brings_its_own_inventory` (and the `re-associate` case that asserts no second inventory), `tests/all/organization_configuration_enables_automation.rs`, and `tests/all/tag_write_timestamps.rs` / `tests/all/enrollment_write_timestamps.rs` for the stamp-only-if-changed rule.

## Steps to Reproduce

1. Read `src/state/automation_enablement.rs:15-18` — the module states that what "enabled" is for an account is written in ONE place, and names the two facts.
2. Read `enable_automation` at `src/state/automation_enablement.rs:62-77` — status to `ENROLLED_STATUS`, `status_reason` cleared, stamp only if changed, plus `ensure_recommended_action_inventory`.
3. Read `associate_account` at `src/state.rs:3970-3988` — the same status/reason/stamp logic written again, without the inventory.
4. Read `src/ops/associate_accounts.rs:289-302` — the inventory half written inline in the handler, guarded by `if guard.is_enrolled(account_id)`, which `associate_account` has just made always true.
5. Confirm the fix is response-neutral: route `associate_account` through `enable_automation` and have it add only the `AnyAllowed` rule mode, then delete the handler's inline inventory call, and re-run `account_association`, `recommended_action_inventory`, `organization_configuration_enables_automation` and the two write-timestamp suites.
