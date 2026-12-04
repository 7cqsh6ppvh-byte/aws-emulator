// SPDX-License-Identifier: CC0-1.0

//! WHICH rate an account-level limit reports as its provisioned value, and that
//! the no-op refusal is made against exactly the rate a read of the limit
//! reports — driven through the router exactly as an SDK drives it (`POST /`
//! with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: every limit reports a provisioned rate, because
//! `LimitType.ProvisionedLimitValue` is "the rate that Amazon Cognito currently
//! enforces for your account" (this service's model) and every limit is enforced
//! at some rate: the rate the account SET where it set one, and otherwise the
//! rate the limit includes, "the default (free) limit value … the rate included
//! at no additional cost" (the same shape), which is what Amazon Cognito
//! enforces until the account provisions more. `UpdateProvisionedLimit` refuses a
//! request for the rate the limit is enforced at, which adjusts nothing, and
//! stores every other rate in the limit's range. The two are one state: the rate
//! a read reports as provisioned is the rate the refusal is made against, so a
//! client that reads a limit and writes the rate back is told it was already the
//! rate in force.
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
//! operations, and the refusal sentence is the one `provisioned_limits.rs`
//! words, both reached through the test crate root rather than copied.

use serde_json::Value;
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    granted_increase, provision, rate_in_force, read_back, rendered, router_and_engine,
    unprovisioned, GRANTED_INCREASE,
};
use super::provisioned_limits::already_in_force_message;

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
                // already, so the request adjusts nothing and the limit stands.
                let (status, payload) = provision(&router, category.name, requested).await;
                assert_eq!(
                    (
                        status,
                        error_code(&payload),
                        error_message(&payload).to_string()
                    ),
                    (400, "InvalidParameterException", already_in_force_message()),
                    "case {case:?}: the rate the read reports in force adjusts nothing, got \
                     {status} with {payload}"
                );
                let unchanged = read_back(&router, &case, category.name).await;
                assert_eq!(
                    unchanged, before,
                    "case {case:?}: a refused update must store nothing, got {unchanged}"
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
async fn the_refusal_is_made_against_the_rate_the_read_reports_as_provisioned() {
    // The agreement the two operations have to keep: a request for the rate a
    // read reports as PROVISIONED adjusts nothing and is refused, and a request
    // for any other rate in the range is an adjustment and is stored. Each row
    // decides which answer it expects from the read alone — the state a client
    // can observe — so the read and the refusal cannot drift apart.
    for category in cognito_idp::state::API_CATEGORIES {
        let (router, engine) = router_and_engine();
        let ceiling = category.free_rate + GRANTED_INCREASE;
        granted_increase(&engine, category, ceiling);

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
            let carried = carried_rate(&reported);
            let in_force = rate_in_force(&case, &reported);

            // Writing back exactly what the read reported: refused, because that
            // rate is the one the limit is already enforced at.
            let (status, payload) = provision(&router, category.name, in_force).await;
            if carried == Some(i64::from(in_force)) {
                assert_eq!(
                    (
                        status,
                        error_code(&payload),
                        error_message(&payload).to_string()
                    ),
                    (400, "InvalidParameterException", already_in_force_message()),
                    "case {case:?}: the rate the read reports as provisioned ({in_force}) \
                     adjusts nothing, got {status} with {payload}"
                );
                let unchanged = read_back(&router, &case, category.name).await;
                assert_eq!(
                    unchanged, reported,
                    "case {case:?}: the refused request must store nothing, got {unchanged}"
                );
            } else {
                assert_eq!(
                    (status, payload.get("Limit")),
                    (200, Some(&rendered(category, in_force))),
                    "case {case:?}: the rate a read reports no provisioned rate for is a write \
                     this account has not made, got {status} with {payload}"
                );
                let stored = read_back(&router, &case, category.name).await;
                assert_eq!(
                    carried_rate(&stored),
                    Some(i64::from(in_force)),
                    "case {case:?}: the write must leave the limit carrying that rate, got \
                     {stored}"
                );
            }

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
            }
        }
    }
}
