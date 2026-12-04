// SPDX-License-Identifier: CC0-1.0

//! Which `UpdateProvisionedLimit` requests the no-op refusal fires on, driven
//! through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: `UpdateProvisionedLimit` "sets the provisioned limit for
//! a specific API category. The value must be between the default limit and your
//! account-level maximum limit in Service Quotas" (this service's model), so
//! every rate from the limit's default rate — the one it reports as
//! `FreeLimitValue`, "the rate included at no additional cost" — up to the
//! account's Service Quotas ceiling is an accepted write, EXCEPT the rate the
//! limit is ALREADY ENFORCED at: that rate is the current provisioned limit the
//! limit reports, so asking for it adjusts nothing and is refused as a
//! malformed parameter with a sentence that quotes no value back. On a limit the
//! account has provisioned nothing on that rate is the default rate, which
//! Amazon Cognito enforces until the account provisions more, so there too the
//! gate fires on exactly the rate a read of the limit reports. A refused request
//! stores nothing.
//!
//! The suite asserts that predicate as a MATRIX, so both directions of the gate
//! are pinned in one place: the rows are every state the limit can be in before
//! the probe (nothing provisioned, and each position of the range provisioned)
//! crossed with every rate the probe can ask for (each position of the range),
//! over every API category this account holds — whose default rates differ. A
//! cell is refused exactly when the rate asked for is the rate the limit is
//! enforced at, and stored otherwise; every cell reads the limit back.
//!
//! The harness — the router that holds the account's quota state, the two calls,
//! the rendering of a limit and the granted Service Quotas increase — is the one
//! `provisioned_limit_reapply.rs` already builds for these operations, and the
//! refusal sentence is the one `provisioned_limits.rs` words, both reached
//! through the test crate root rather than copied.

use serde_json::Value;
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    granted_increase, provision, read_back, rendered, router_and_engine, unprovisioned,
    GRANTED_INCREASE,
};
use super::provisioned_limits::already_in_force_message;

/// What this account has put in force for a limit before the probe runs.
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
    /// of it reports and the one rate the gate refuses.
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

/// Assert that `requested` is stored for `category` and read back as the limit.
async fn assert_stored(
    router: &MultiServiceRouter,
    case: &str,
    category: &cognito_idp::state::ApiCategory,
    requested: i32,
) {
    let expected = rendered(category, requested);
    let (status, answered) = provision(router, category.name, requested).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a rate the limit does not report in force is an accepted write, got \
         {status} with {answered}"
    );
    assert_eq!(
        answered.get("Limit"),
        Some(&expected),
        "case {case:?}: the update must answer the limit it stored, got {answered}"
    );
    let reported = read_back(router, case, category.name).await;
    assert_eq!(
        reported, expected,
        "case {case:?}: the read must render the stored limit, got {reported}"
    );
}

/// Assert that `requested` is refused as the rate the limit is already enforced
/// at and that the limit still reports `expected`.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    category: &cognito_idp::state::ApiCategory,
    requested: i32,
    expected: &Value,
) {
    let (status, payload) = provision(router, category.name, requested).await;
    assert_eq!(
        (
            status,
            error_code(&payload),
            error_message(&payload).to_string()
        ),
        (400, "InvalidParameterException", already_in_force_message()),
        "case {case:?}: asking for the rate the limit is enforced at ({requested}) adjusts \
         nothing, got {status} with {payload}"
    );
    let reported = read_back(router, case, category.name).await;
    assert_eq!(
        &reported, expected,
        "case {case:?}: a refused update must store nothing, got {reported}"
    );
}

#[tokio::test]
async fn the_refusal_fires_exactly_on_a_request_for_the_rate_the_limit_is_enforced_at() {
    for category in cognito_idp::state::API_CATEGORIES {
        // The account's range is opened by a granted Service Quotas increase —
        // the only thing that moves that ceiling — so that positions strictly
        // inside the range exist for every limit.
        let ceiling = category.free_rate + GRANTED_INCREASE;
        let range = positions(category.free_rate, ceiling);

        let mut standings = vec![Standing::Unadjusted];
        // Every position of the range ABOVE the rate a fresh limit is enforced
        // at is a rate this account can really provision, so every one of them
        // is a standing a row measures the probe against; the default rate is
        // not, because a limit standing there is already enforced at it.
        standings.extend(
            range
                .iter()
                .filter(|(_, rate)| *rate != category.free_rate)
                .map(|(_, rate)| Standing::Provisioned(*rate)),
        );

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

                // Bring the limit into the state this row measures the probe
                // against: the account provisions that rate over the wire, so
                // the state the probe sees is one this API really produced.
                if let Some(rate) = standing.provisioned() {
                    assert_stored(&router, &format!("{case} (standing set up)"), category, rate)
                        .await;
                }

                let standing_reports = standing.reported(category);
                let reported = read_back(&router, &case, category.name).await;
                assert_eq!(
                    reported, standing_reports,
                    "case {case:?}: the limit before the probe must report \
                     {standing_reports}, got {reported}"
                );

                // The predicate itself: a request for the rate the limit is
                // ENFORCED at adjusts nothing and is refused; every other rate
                // in the range moves the limit and is stored.
                if standing.enforced(category) == *requested {
                    assert_refused(&router, &case, category, *requested, &reported).await;
                } else {
                    assert_stored(&router, &case, category, *requested).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn reading_the_limit_never_changes_which_rate_the_account_may_provision() {
    // The gate reads the rate the limit is ENFORCED at, which a read does not
    // move: reading the limit — any number of times — provisions nothing, so the
    // limit still reports the rate it includes as the rate in force, a request
    // for that rate is still the one this operation refuses, and the rate above
    // it is still an accepted write.
    const READS: usize = 3;

    for category in cognito_idp::state::API_CATEGORIES {
        let (router, engine) = router_and_engine();
        let case = format!("{} read {READS} times before the write", category.name);
        // A granted increase opens the range, so there is a rate above the one
        // in force for the control below.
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
        // limit is enforced at and a request for it still adjusts nothing.
        assert_refused(
            &router,
            &format!("{case}, the rate in force"),
            category,
            category.free_rate,
            &unadjusted,
        )
        .await;
        assert_stored(
            &router,
            &format!("{case}, one step above the rate in force"),
            category,
            category.free_rate + 1,
        )
        .await;
        // And the rate the write put in force is the one the gate now fires on.
        assert_refused(
            &router,
            &format!("{case}, the raised rate re-applied"),
            category,
            category.free_rate + 1,
            &rendered(category, category.free_rate + 1),
        )
        .await;
    }
}
