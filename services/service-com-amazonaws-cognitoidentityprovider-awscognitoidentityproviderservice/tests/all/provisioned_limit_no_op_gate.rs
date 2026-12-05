// SPDX-License-Identifier: CC0-1.0

//! Whether `UpdateProvisionedLimit` has a NO-OP gate — a request it refuses for
//! asking for the rate the limit already holds — driven through the router
//! exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! It has none, and this suite is what pins that. The rule under test:
//! `UpdateProvisionedLimit` "sets the provisioned limit for a specific API
//! category. The value must be between the default limit and your account-level
//! maximum limit in Service Quotas" (this service's model), so every rate from
//! the limit's default rate — the one it reports as `FreeLimitValue`, "the rate
//! included at no additional cost" — up to the account's Service Quotas ceiling
//! is an accepted write, and what the limit already holds decides nothing: a
//! request for the rate the limit is ALREADY ENFORCED at is answered with the
//! limit at that rate, so the only thing that refuses a rate is the rate
//! leaving the account's range.
//!
//! The suite asserts that as a MATRIX, so the whole range of the predicate is
//! pinned in one place: the rows are every state the limit can be in before the
//! write (nothing provisioned, and each position of the range provisioned)
//! crossed with every rate the write can ask for (each position of the range),
//! over every API category this account holds — whose default rates differ.
//! Every cell is accepted, answers the limit at the rate it asked for and is
//! read back.
//!
//! The harness — the router that holds the account's quota state, the two calls,
//! the rendering of a limit and the granted Service Quotas increase — is the one
//! `provisioned_limit_reapply.rs` already builds for these operations, reached
//! through the test crate root rather than copied.

use serde_json::Value;
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::provisioned_limit_reapply::{
    assert_stored, granted_increase, read_back, rendered, router_and_engine, unprovisioned,
    GRANTED_INCREASE,
};

/// What this account has put in force for a limit before the write runs.
#[derive(Debug, Clone, Copy)]
enum Standing {
    /// Nothing: the account has not adjusted this limit at all, so the limit is
    /// enforced at — and reports — the category's default rate.
    Unadjusted,
    /// A rate this account provisioned, which the limit now reports in force.
    Provisioned(i32),
}

impl Standing {
    /// The limit a read reports in this state: the rate the account provisioned
    /// where it set one, and the rate the category includes where it set none.
    fn reported(self, category: &cognito_idp::state::ApiCategory) -> Value {
        match self {
            Self::Unadjusted => unprovisioned(category),
            Self::Provisioned(rate) => rendered(category, rate),
        }
    }

    /// The rate the limit is ENFORCED at in this state, which is the rate a read
    /// of it reports.
    fn enforced(self, category: &cognito_idp::state::ApiCategory) -> i32 {
        match self {
            Self::Unadjusted => category.free_rate,
            Self::Provisioned(rate) => rate,
        }
    }

    /// The rate this account itself set, if any — the write a row makes to bring
    /// the limit into this state.
    fn provisioned(self) -> Option<i32> {
        match self {
            Self::Unadjusted => None,
            Self::Provisioned(rate) => Some(rate),
        }
    }
}

/// The positions of the account's range for a limit whose default rate is
/// `default_rate` and whose ceiling is `ceiling`, each named by the position it
/// occupies: the two bounds, one step inside the floor and the midpoint.
fn positions(default_rate: i32, ceiling: i32) -> Vec<(&'static str, i32)> {
    vec![
        ("the floor of the range (the default rate)", default_rate),
        ("one step above the floor", default_rate + 1),
        ("the midpoint of the range", (default_rate + ceiling) / 2),
        ("the account's ceiling", ceiling),
    ]
}

#[tokio::test]
async fn no_request_is_refused_for_asking_for_the_rate_the_limit_is_enforced_at() {
    for category in cognito_idp::state::API_CATEGORIES {
        // The account's range is opened by a granted Service Quotas increase —
        // the only thing that moves that ceiling — so that positions strictly
        // inside the range exist for every limit.
        let ceiling = category.free_rate + GRANTED_INCREASE;
        let range = positions(category.free_rate, ceiling);

        let mut standings = vec![Standing::Unadjusted];
        // Every position of the range is a rate this account can really
        // provision, so every one of them is a standing a row measures the
        // write against — the default rate included, which is the rate a fresh
        // limit is already enforced at.
        standings.extend(range.iter().map(|(_, rate)| Standing::Provisioned(*rate)));

        for standing in standings {
            for (position, requested) in &range {
                let (router, engine) = router_and_engine();
                let granted = granted_increase(&engine, category, ceiling);
                assert_eq!(
                    granted, ceiling,
                    "case {:?}: the granted increase must be the ceiling in force, got {granted}",
                    category.name
                );

                let case = format!(
                    "{} standing at {standing:?} asked for {requested} ({position}, ceiling \
                     {ceiling})",
                    category.name
                );

                // Bring the limit into the state this row measures the write
                // against: the account provisions that rate over the wire, so
                // the state the write sees is one this API really produced.
                if let Some(rate) = standing.provisioned() {
                    assert_stored(&router, &format!("{case} (standing set up)"), category, rate)
                        .await;
                }

                let standing_reports = standing.reported(category);
                let reported = read_back(&router, &case, category.name).await;
                assert_eq!(
                    reported, standing_reports,
                    "case {case:?}: the limit before the write must report \
                     {standing_reports}, got {reported}"
                );

                // The predicate itself: whether the rate asked for is the rate
                // the limit is enforced at or any other rate of the range, the
                // write is accepted and answers the limit at the rate asked
                // for. The cases where it IS that rate are the convergent write
                // a reconciliation makes.
                let repeats_rate_in_force = standing.enforced(category) == *requested;
                assert_stored(
                    &router,
                    &format!("{case} (repeats the rate in force: {repeats_rate_in_force})"),
                    category,
                    *requested,
                )
                .await;
            }
        }
    }
}

#[tokio::test]
async fn reading_the_limit_never_changes_which_rate_the_account_may_provision() {
    // A read does not move the rate the limit is enforced at: reading the limit
    // — any number of times — provisions nothing, so the limit still reports the
    // rate it includes as the rate in force, and a write of that rate, of the
    // rate above it and of either one again is accepted all the same.
    const READS: usize = 3;

    for category in cognito_idp::state::API_CATEGORIES {
        let (router, engine) = router_and_engine();
        let case = format!("{} read {READS} times before the write", category.name);
        // A granted increase opens the range, so there is a rate above the one
        // in force for the row below.
        granted_increase(&engine, category, category.free_rate + GRANTED_INCREASE);

        let unadjusted = unprovisioned(category);
        for read in 1..=READS {
            let reported = read_back(&router, &format!("{case} (read {read})"), category.name).await;
            assert_eq!(
                reported, unadjusted,
                "case {case:?}: read {read} must report the included rate in force, got {reported}"
            );
        }

        // The reads moved nothing, so the included rate is still the rate the
        // limit is enforced at, and asking for it leaves it there.
        assert_stored(
            &router,
            &format!("{case}, the rate in force"),
            category,
            category.free_rate,
        )
        .await;
        assert_stored(
            &router,
            &format!("{case}, one step above the rate in force"),
            category,
            category.free_rate + 1,
        )
        .await;
        // And the rate the write put in force is accepted again.
        assert_stored(
            &router,
            &format!("{case}, the raised rate re-applied"),
            category,
            category.free_rate + 1,
        )
        .await;
    }
}
