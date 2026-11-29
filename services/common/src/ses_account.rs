// SPDX-License-Identifier: CC0-1.0

//! The ACCOUNT'S SENDING SWITCH: the one account-wide email-sending flag both Amazon SES
//! APIs write and read.
//!
//! Amazon SES publishes TWO APIs over ONE account: the classic `awsQuery` surface
//! (`UpdateAccountSendingEnabled` / `GetAccountSendingEnabled`) and the v2 REST surface
//! (`PutAccountSendingAttributes` / `GetAccount`'s `SendingEnabled`). There is exactly one
//! account-level sending switch per account per Region, so a write through either API is
//! what the other API's read reports, and the SAME switch gates the data plane: while it is
//! off, every send is refused as paused, whichever API paused it.
//!
//! So the switch lives HERE, once in the shared engine, rather than in each surface's own
//! store — exactly as the account's identities ([`super::ses_identities`]) and configuration
//! sets ([`super::ses_configuration_sets`]) do. Each surface keeps its own copy of the flag
//! as part of its account record, because each reports it through members its own model
//! declares; what this registry adds is the ONE value those copies are brought back to.
//!
//! Nothing here names a wire shape: the switch is a boolean, and each surface spells it onto
//! the member ITS model carries.

/// The account's one email-sending switch, as every API over that account reads it.
///
/// The record is a singleton rather than a table: the switch is per account and Region, and
/// the emulator serves one account in one Region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SesAccountSendingSwitch {
    /// Whether the account may send email at all.
    enabled: bool,
}

impl Default for SesAccountSendingSwitch {
    /// The switch of an account nobody has written: Amazon SES lets a new account send, and
    /// the account operations are what pause it.
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl SesAccountSendingSwitch {
    /// Whether the account may send email, as the account holds it.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Record `enabled` as the account's switch.
    ///
    /// What a surface that has just written its own copy of the switch publishes, so the
    /// other APIs over this account report that write from the moment the call returns.
    pub fn publish(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Bring one surface's copy of the switch and the account's switch back into agreement.
    ///
    /// `held` is the surface's own copy — the value its reads report and its send path gates
    /// on — and `agreed` is the value the two last agreed on, which the surface stores beside
    /// it. A copy that has MOVED since that agreement (`held != agreed`) is the newer value,
    /// so it becomes the account's; otherwise the account's value is adopted, which is how a
    /// write made through another API arrives. Either way the two agree afterwards, and the
    /// agreement is recorded so the next reconciliation can tell a local write from a
    /// remote one.
    pub fn reconcile(&mut self, held: &mut bool, agreed: &mut bool) {
        if *held == *agreed {
            *held = self.enabled;
        } else {
            self.enabled = *held;
        }
        *agreed = self.enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_nobody_has_written_may_send() {
        assert!(
            SesAccountSendingSwitch::default().enabled(),
            "case fresh: expected a new account's switch to be on, got {:?}",
            SesAccountSendingSwitch::default()
        );
    }

    #[test]
    fn a_surface_whose_copy_moved_publishes_it_and_one_that_did_not_adopts() {
        // Each row: the account's switch, one surface's copy and the value the two last
        // agreed on, then the switch and the copy the reconciliation leaves.
        let cases: &[(&str, bool, bool, bool, bool)] = &[
            ("nothing moved", true, true, true, true),
            ("nothing moved, both off", false, false, false, false),
            ("the copy was paused here", true, false, true, false),
            ("the copy was resumed here", false, true, false, true),
            ("another API paused the account", false, true, true, false),
            ("another API resumed the account", true, false, false, true),
        ];
        for (case, account, held, agreed, expected) in cases {
            let mut switch = SesAccountSendingSwitch::default();
            switch.publish(*account);
            let mut held = *held;
            let mut agreed = *agreed;
            switch.reconcile(&mut held, &mut agreed);
            assert_eq!(
                (switch.enabled(), held, agreed),
                (*expected, *expected, *expected),
                "case {case:?}: expected the account, the copy and the agreement to be \
                 {expected}, got {:?}",
                (switch.enabled(), held, agreed)
            );
        }
    }

    #[test]
    fn a_published_write_is_what_the_next_reconciliation_hands_the_other_surface() {
        let mut switch = SesAccountSendingSwitch::default();
        // One surface writes its copy and publishes it.
        switch.publish(false);
        // The other surface, whose copy never moved, adopts it.
        let mut held = true;
        let mut agreed = true;
        switch.reconcile(&mut held, &mut agreed);
        assert!(
            !held,
            "case cross-API: expected the other surface to adopt the published pause, got \
             {held:?}"
        );
    }
}
