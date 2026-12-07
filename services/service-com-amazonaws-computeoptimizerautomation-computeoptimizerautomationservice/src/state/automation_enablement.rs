// SPDX-License-Identifier: CC0-1.0

//! ENABLING the Automation feature for one account: the write that enabling it
//! consists of.
//!
//! Three operations are documented as enabling Automation for an account:
//! `UpdateEnrollmentConfiguration` ("Active - Enables the Automation feature for
//! your account"), `AssociateAccounts` (an association "automatically enables
//! the Automation feature" for a member account that "has not previously enabled"
//! it) and `PutOrganizationEnrollmentConfiguration`, whose configuration "sets
//! the organization rule mode on the specified account, organizational unit (OU),
//! or organization root and enables Automation for affected member accounts that
//! have opted in to Compute Optimizer"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`).
//!
//! What "enabled" IS has to be the same fact in all three, so it is written in
//! ONE place here: the account's enrollment reports the enrolled
//! [`ENROLLED_STATUS`], and the recommended actions the analysis that enrollment
//! starts produces are recorded for it. Otherwise one path would leave an account
//! this service calls enabled while another reader of the same account reports
//! the feature off, or an enabled account with nothing to list, preview or
//! automate.
//!
//! The association path reaches the same two facts through
//! [`super::ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState::associate_account`],
//! which writes that status beside the `AnyAllowed` organization rule mode the
//! association itself records.

use super::{
    ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState, ENROLLED_STATUS,
};

impl ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState {
    /// Enable the Automation feature for `account_id`.
    ///
    /// Two writes, because that is what the feature being enabled for an account
    /// consists of in this service:
    ///
    /// * the account's enrollment reports [`ENROLLED_STATUS`] — "the one status
    ///   under which the account may perform this service's actions" — and the
    ///   `statusReason` that explained whatever status it was in before is
    ///   dropped, the reason belonging to the status it explains;
    /// * the account's recommended-action inventory is recorded
    ///   ([`Self::ensure_recommended_action_inventory`]), because Compute
    ///   Optimizer analyses an account's resources once it is opted in to
    ///   Automation and every read path and `StartAutomationEvent` compute from
    ///   that one store — so an enabled account has something to list, preview
    ///   and automate without any call having supplied it.
    ///
    /// Idempotent: enabling an account that is already enabled rewrites neither
    /// its configuration nor an action already recorded. Answers whether the
    /// stored enrollment CHANGED, and `at` is stamped as the account's
    /// `lastUpdatedTimestamp` only when it did, so a repeat moves no timestamp.
    ///
    /// An account the enrollment store has no entry for GAINS one: the entry is
    /// what makes the account one this service knows and reports
    /// ([`Self::accounts_in_order`]), and an account reported as enabled must be
    /// reported at all.
    pub fn enable_automation(
        &mut self,
        account_id: &str,
        at: ::aws_smithy_types::DateTime,
    ) -> bool {
        let enrollment = self.enrollments.entry(account_id.to_string()).or_default();
        let mut changed = false;
        if enrollment.status != ENROLLED_STATUS {
            enrollment.status = ENROLLED_STATUS.to_string();
            changed = true;
        }
        if enrollment.status_reason.is_some() {
            enrollment.status_reason = None;
            changed = true;
        }
        if changed {
            enrollment.last_updated_timestamp = Some(at);
        }
        self.ensure_recommended_action_inventory(account_id);
        changed
    }
}
