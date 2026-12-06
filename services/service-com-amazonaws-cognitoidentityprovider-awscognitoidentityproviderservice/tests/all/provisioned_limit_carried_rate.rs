// SPDX-License-Identifier: CC0-1.0

//! WHICH rate an account-level limit reports as its provisioned value, and that
//! a write of exactly that rate leaves it reporting the same rate — driven
//! through the router exactly as an SDK drives it (`POST /`
//! with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: every limit reports a provisioned rate, because
//! `LimitType.ProvisionedLimitValue` is "the rate that Amazon Cognito currently
//! enforces for your account" (this service's model) and every limit is enforced
//! at some rate: the rate the account SET where it set one, and otherwise the
//! rate the limit includes, "the default (free) limit value … the rate included
//! at no additional cost" (the same shape), which is what Amazon Cognito
//! enforces until the account provisions more. `UpdateProvisionedLimit` stores
//! a rate in the limit's range the account has not provisioned yet, the rate the
//! limit is merely enforced at included, and refuses a repeat of the rate the
//! account itself provisioned. The two are one state: the rate
//! a read reports as provisioned is the rate the limit stands at after a write
//! of it, accepted or refused, so a client that reads a limit and writes the
//! rate back reads the same rate again.
//!
//! The rows span what the rule generalises over: the limit (every API category
//! this account holds, whose included rates differ), where the rate sits in the
//! account's range (its floor — the rate the limit includes — one step above it,
//! the midpoint and the account's ceiling), and the state the limit is read in
//! (nothing provisioned, and a rate provisioned). Every row reads the limit over
//! the wire before and after each call, so the state a caller can observe is
//! what is asserted.
//!
//! The harness — the router that holds the account's quota state, the two calls,
//! the rendering of a limit in either state and the granted Service Quotas
//! increase — is the one `provisioned_limit_reapply.rs` already builds for these
//! operations, reached through the test crate root rather than copied.

use serde_json::Value;
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    granted_increase, provision, rate_in_force, read_back, rendered, router_and_engine,
    unprovisioned, GRANTED_INCREASE,
};
use super::provisioned_limits::SAME_AS_PROVISIONED_MESSAGE;

/// The rate a read reports as the limit's provisioned rate, or `None` when the
/// answer carries no such member at all.
fn carried_rate(limit: &Value) -> Option<i64> {
    limit.get("ProvisionedLimitValue").and_then(Value::as_i64)
}

#[tokio::test]
async fn a_read_reports_the_rate_the_limit_is_enforced_at_in_either_state() {
    for category in cognito_idp::state::API_CATEGORIES {
        // A granted Service Quotas increase — the only thing that moves the
        // account's ceiling — opens the range, so positions strictly inside it
        // exist for every limit.
        let ceiling = category.free_rate + GRANTED_INCREASE;
        let rows = [
            ("the floor of the range (the included rate)", category.free_rate),
            ("one step above the floor", category.free_rate + 1),
            ("the midpoint of the range", (category.free_rate + ceiling) / 2),
            ("the account's ceiling", ceiling),
        ];

        for (position, requested) in rows {
            // One account per cell, so the limit really is one this account has
            // set nothing on when the cell starts.
            let (router, engine) = router_and_engine();
            let case = format!(
                "{} set to {requested} ({position}, ceiling {ceiling})",
                category.name
            );
            granted_increase(&engine, category, ceiling);

            // Nothing set: the read reports the rate the limit includes, as the
            // rate included at no additional cost AND as the rate in force.
            let before = read_back(&router, &case, category.name).await;
            assert_eq!(
                carried_rate(&before),
                Some(i64::from(category.free_rate)),
                "case {case:?}: a limit the account has set nothing on is enforced at the rate \
                 it includes, got {before}"
            );
            assert_eq!(
                before,
                unprovisioned(category),
                "case {case:?}: such a read reports that rate and the definition that \
                 identifies the limit, got {before}"
            );
            assert_eq!(
                rate_in_force(&case, &before),
                category.free_rate,
                "case {case:?}: the rate in force there is the rate the limit includes, got \
                 {before}"
            );

            if requested == category.free_rate {
                // The floor of the range is the rate the limit is enforced at
                // already, but the account has asked for nothing, so this write
                // provisions it and leaves the limit reporting that same rate.
                let (status, answered) = provision(&router, category.name, requested).await;
                assert_eq!(
                    (status, answered.get("Limit")),
                    (200, Some(&rendered(category, requested))),
                    "case {case:?}: the first write of the rate the read reports in force is \
                     stored, got {status} with {answered}"
                );
                let unchanged = read_back(&router, &case, category.name).await;
                assert_eq!(
                    unchanged, before,
                    "case {case:?}: the limit must still report that rate, got {unchanged}"
                );
                continue;
            }

            // The account sets a rate: that rate is the one the limit now
            // reports, in the answer and in every read after it.
            let (status, answered) = provision(&router, category.name, requested).await;
            assert_eq!(
                (status, answered.get("Limit")),
                (200, Some(&rendered(category, requested))),
                "case {case:?}: a rate inside the account's range is stored and answered, got \
                 {status} with {answered}"
            );
            let after = read_back(&router, &case, category.name).await;
            assert_eq!(
                carried_rate(&after),
                Some(i64::from(requested)),
                "case {case:?}: the limit must report the rate the account set, got {after}"
            );
            assert_eq!(
                after,
                rendered(category, requested),
                "case {case:?}: the read must render the stored limit, got {after}"
            );
        }
    }
}

#[tokio::test]
async fn the_rate_the_read_reports_as_provisioned_is_the_rate_a_write_of_it_leaves_in_force() {
    // The agreement the two operations have to keep: a request for the rate a
    // read reports as PROVISIONED leaves the limit reporting that same rate,
    // whether it is the write that provisions the rate (accepted) or a repeat of
    // the rate the account already provisioned (refused as no adjustment), and
    // any other rate in the range is stored. Each
    // row decides which rate it writes from the read alone — the state a client
    // can observe — so the read and the write cannot drift apart.
    for category in cognito_idp::state::API_CATEGORIES {
        let (router, engine) = router_and_engine();
        let ceiling = category.free_rate + GRANTED_INCREASE;
        granted_increase(&engine, category, ceiling);

        // The rate this ACCOUNT has provisioned so far, which is what decides
        // whether a write of the reported rate provisions it or repeats it. It
        // starts at none: a fresh limit is enforced at the rate it includes
        // without the account having asked for it.
        let mut account_provisioned: Option<i32> = None;

        // The rates each step of the row writes back: the floor of the range,
        // the midpoint and the ceiling, so the limit is read in the
        // nothing-provisioned state once and in a provisioned state at rates
        // that differ from the included one.
        for (position, next) in [
            ("the included rate", category.free_rate),
            ("the midpoint of the range", (category.free_rate + ceiling) / 2),
            ("the account's ceiling", ceiling),
        ] {
            let case = format!("{} reconciled to {next} ({position})", category.name);
            let reported = read_back(&router, &case, category.name).await;
            let in_force = rate_in_force(&case, &reported);

            // Writing back exactly what the read reported: accepted where the
            // account had provisioned nothing at that rate, refused where it
            // had, and the limit reports the same rate either way.
            let (status, payload) = provision(&router, category.name, in_force).await;
            if account_provisioned == Some(in_force) {
                assert_eq!(
                    (
                        status,
                        error_code(&payload),
                        error_message(&payload).to_string()
                    ),
                    (
                        400,
                        "InvalidParameterException",
                        SAME_AS_PROVISIONED_MESSAGE.to_string()
                    ),
                    "case {case:?}: the rate the account provisioned ({in_force}) adjusts \
                     nothing, got {status} with {payload}"
                );
            } else {
                assert_eq!(
                    (status, payload.get("Limit")),
                    (200, Some(&rendered(category, in_force))),
                    "case {case:?}: the first write of the rate the read reports in force \
                     ({in_force}) is stored, got {status} with {payload}"
                );
                account_provisioned = Some(in_force);
            }
            let stored = read_back(&router, &case, category.name).await;
            assert_eq!(
                carried_rate(&stored),
                Some(i64::from(in_force)),
                "case {case:?}: the write must leave the limit carrying that rate, got \
                 {stored}"
            );
            assert_eq!(
                stored, reported,
                "case {case:?}: the limit must stand where the read found it, got {stored}"
            );

            // Move the limit on to the next row's rate, unless it already
            // carries it: an adjustment the account has not made is stored,
            // which is what gives the next row a provisioned rate to be read.
            if carried_rate(&read_back(&router, &case, category.name).await)
                != Some(i64::from(next))
            {
                let (status, answered) = provision(&router, category.name, next).await;
                assert_eq!(
                    (status, answered.get("Limit")),
                    (200, Some(&rendered(category, next))),
                    "case {case:?}: a rate the account has not provisioned is stored, got \
                     {status} with {answered}"
                );
                account_provisioned = Some(next);
            }
        }
    }
}
