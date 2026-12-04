// SPDX-License-Identifier: CC0-1.0

//! What this account knows about a role having been USED: the detail a reader of a role
//! reports as its `RoleLastUsed`.
//!
//! "Contains information about the last time that an IAM role was used. This includes the
//! date and time and the Region in which the role was last used" (`Role$RoleLastUsed`), so
//! the detail is not a fact about how the role is CONFIGURED: it is a fact about work that
//! was performed under it. A role nothing has acted as carries the empty detail
//! ([`super::reported_role_last_used`]) and no date is invented for it; a role something has
//! acted as carries the instant and the Region of that use, and every reader of the role
//! reports what this store holds ([`super::reported_role`], and so `GetRole`, `ListRoles` —
//! which withholds the member — and `GetAccountAuthorizationDetails`).
//!
//! The use itself happens OUTSIDE this service: the service that takes a role on is the one
//! that knows it acted, and in which Region it acted — a scheduled job performing a run under
//! the execution role a client granted it, a function invoked under its execution role. So
//! that service records the use here, through [`IamState::record_role_use`], against the very
//! record `iam:CreateRole` wrote; nothing in this store moves the detail on its own, and no
//! read of a role records a use.
//!
//! Only the LAST use is kept, which is what the member states: a use recorded at an instant
//! the held detail is already at or past leaves it where it is, so the detail is the newest
//! use whatever order two of them are recorded in, and one record per role bounds what this
//! adds to the store.

use crate::ops::types::RoleLastUsed;

use super::ComAmazonawsIamAwsidentitymanagementv20100508State as IamState;

impl IamState {
    /// Record that the role `role_arn` names was used, in `region`, at `when` — the detail
    /// `GetRole` then reports as that role's `RoleLastUsed`.
    ///
    /// The role is resolved exactly as every other reader of a caller-supplied role ARN
    /// resolves one ([`::service_common::iam_role::role_name`] and [`super::name_key`]), so a
    /// value that names no role of this account — another account's role, an ARN of another
    /// entity type, a value that is no ARN at all — records nothing and answers `false`, as
    /// does a name this account holds no role under. `true` says the account's own record now
    /// carries the use.
    ///
    /// An instant the held detail is already at or past leaves it where it is: the member is
    /// the LAST use, so two uses recorded out of order still leave the newest one reported.
    pub fn record_role_use(
        &mut self,
        role_arn: &str,
        region: &str,
        when: ::aws_smithy_types::DateTime,
    ) -> bool {
        let Some(role_name) = ::service_common::iam_role::role_name(role_arn) else {
            return false;
        };
        let Some(role) = self.roles.get_mut(&super::name_key(role_name)) else {
            return false;
        };
        let already_newer = role
            .role_last_used
            .as_ref()
            .and_then(|used| used.last_used_date)
            .is_some_and(|held| held.secs() >= when.secs());
        if !already_newer {
            role.role_last_used = Some(RoleLastUsed {
                last_used_date: Some(when),
                region: Some(region.to_string()),
            });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The role every case below acts as, held where IAM holds the account's roles.
    fn account_with_role(role_name: &str) -> (IamState, String) {
        let mut store = IamState::default();
        let arn = format!(
            "arn:aws:iam::{}:role/{role_name}",
            ::engine::emulator_account_id()
        );
        store.roles.insert(
            super::super::name_key(role_name),
            crate::ops::types::Role {
                path: "/".to_string(),
                role_name: role_name.to_string(),
                role_id: format!("AROA{}", role_name.to_uppercase()),
                arn: arn.clone(),
                create_date: ::aws_smithy_types::DateTime::from_secs(1_700_000_000),
                assume_role_policy_document: None,
                description: None,
                max_session_duration: None,
                max_signin_session_duration: None,
                permissions_boundary: None,
                tags: None,
                role_last_used: None,
                source_role_template: None,
            },
        );
        (store, arn)
    }

    /// RULE: a use recorded against a role of this account is what a reader of that role
    /// reports, with the instant and the Region of the use. The rows differ along the form the
    /// role is addressed by.
    #[test]
    fn a_recorded_use_is_what_a_reader_of_the_role_reports() {
        let (mut store, arn) = account_with_role("ScheduledQueryRuns");
        let at = ::aws_smithy_types::DateTime::from_secs(1_700_000_600);
        let recorded = store.record_role_use(&arn, "eu-west-2", at);
        assert!(recorded, "a role this account holds records its use");
        let reported = store
            .roles
            .get(&super::super::name_key("scheduledqueryruns"))
            .and_then(|role| super::super::reported_role(role.clone()).role_last_used)
            .unwrap_or_default();
        assert_eq!(
            (reported.last_used_date, reported.region.as_deref()),
            (Some(at), Some("eu-west-2")),
            "expected the use that was recorded, got {reported:?}"
        );
    }

    /// RULE: only the LAST use is kept — a use recorded at an earlier instant than the one the
    /// role already carries leaves the detail where it is.
    #[test]
    fn the_newest_use_is_the_one_reported() {
        let (mut store, arn) = account_with_role("Executions");
        let newest = ::aws_smithy_types::DateTime::from_secs(1_700_000_900);
        for (case, at, region, expected_region) in [
            ("the first use", newest, "eu-west-2", "eu-west-2"),
            (
                "a use older than the one held",
                ::aws_smithy_types::DateTime::from_secs(1_700_000_100),
                "us-east-1",
                "eu-west-2",
            ),
        ] {
            store.record_role_use(&arn, region, at);
            let reported = store
                .roles
                .get(&super::super::name_key("executions"))
                .and_then(|role| role.role_last_used.clone())
                .unwrap_or_default();
            assert_eq!(
                (reported.last_used_date, reported.region.as_deref()),
                (Some(newest), Some(expected_region)),
                "case {case:?}: expected the newest use, got {reported:?}"
            );
        }
    }

    /// RULE: a value that names no role of this account records nothing.
    #[test]
    fn a_value_naming_no_role_of_this_account_records_nothing() {
        let (mut store, _) = account_with_role("Executions");
        let at = ::aws_smithy_types::DateTime::from_secs(1_700_000_600);
        for (case, addressed) in [
            (
                "a role this account holds nothing under",
                format!(
                    "arn:aws:iam::{}:role/absent",
                    ::engine::emulator_account_id()
                ),
            ),
            (
                "a role of another account",
                "arn:aws:iam::210987654321:role/Executions".to_string(),
            ),
            (
                "an ARN of another entity type",
                format!(
                    "arn:aws:iam::{}:user/Executions",
                    ::engine::emulator_account_id()
                ),
            ),
            ("a value that is no ARN at all", "Executions".to_string()),
        ] {
            let recorded = store.record_role_use(&addressed, "eu-west-2", at);
            assert!(!recorded, "case {case:?}: nothing is recorded for it");
            let held = store
                .roles
                .get(&super::super::name_key("executions"))
                .and_then(|role| role.role_last_used.clone());
            assert!(
                held.is_none(),
                "case {case:?}: the role's own detail stays empty, got {held:?}"
            );
        }
    }
}
