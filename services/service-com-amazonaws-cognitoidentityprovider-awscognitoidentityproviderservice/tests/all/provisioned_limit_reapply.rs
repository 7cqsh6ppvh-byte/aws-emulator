// SPDX-License-Identifier: CC0-1.0

//! Sending `UpdateProvisionedLimit` the rate a read of the limit just reported,
//! driven through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.UpdateProvisionedLimit`).
//!
//! The rule under test: `UpdateProvisionedLimit` "sets the provisioned limit for
//! a specific API category. The value must be between the default limit and your
//! account-level maximum limit in Service Quotas" (this service's model), so a
//! rate inside the account's range for the limit is stored and answered as the
//! limit's `ProvisionedLimitValue` — ONCE. A request for the rate this ACCOUNT
//! has already provisioned adjusts nothing and is refused
//! `InvalidParameterException` with the one sentence that states the relation
//! and no value, so the rate a read reports can be written back exactly once:
//! the write that provisions it is stored, and every repeat of it is refused
//! while the limit stays where it stands. A rate outside
//! the range is refused on
//! the bound it missed: above the ceiling with `ServiceQuotaExceededException`,
//! below the included rate with `InvalidParameterException`. Every refused
//! request stores nothing, so the limit a later read reports is the one that was
//! already in force.
//!
//! The suite varies the state the rate in force comes from (the included rate,
//! with nothing provisioned, and a rate a provisioning stored), the width of the
//! account's range (none, so the included rate is both bounds at once, and one a
//! granted quota increase opened), how many times the same value is re-applied,
//! the position of an accepted rate in the range, and the limit itself — every
//! API category this account holds, whose included rates differ. The wire
//! harness is the one `log_delivery_configuration.rs` already builds for this
//! service, reached through the test crate root rather than copied; this suite
//! mounts its own router so it holds the engine the account's quota state lives
//! in.
//!
//! The suite varies the state the rate in force comes from (the included rate,
//! with nothing provisioned, and a rate a provisioning stored), the width of the
//! account's range (none, so the included rate is both bounds at once, and one a
//! granted quota increase opened), how many times the same value is re-applied,
//! the position of an accepted rate in the range, and the limit itself — every
//! API category this account holds, whose included rates differ. The wire
//! harness is the one `log_delivery_configuration.rs` already builds for this
//! service, reached through the test crate root rather than copied; this suite
//! mounts its own router so it holds the engine the account's quota state lives
//! in.

use serde_json::{json, Value};
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use super::log_delivery_configuration::{call, error_code, error_message, ok};
// The three refusal sentences this suite asserts are the ones the sibling suite
// already words, so they have one home in this test crate.
use super::provisioned_limits::{
    above_ceiling_message, below_included_message, SAME_AS_PROVISIONED_MESSAGE,
};

/// How many times a rate this account provisioned is re-applied: more than
/// twice, so the answer is asserted beyond the first repeat.
const REPEATS: usize = 3;

/// A rate no account's Service Quotas ceiling reaches, as a client asking for an
/// absurd rate sends it.
///
/// Shared with the sibling suites that send it (`provisioned_limit_first_write.rs`,
/// `provisioned_limit_per_limit_scope.rs`), so the rate has one home in this test
/// crate.
pub const FAR_PAST_ANY_CEILING: i32 = 2_000_000_000;

/// How far above a limit's included rate a granted Service Quotas increase raises the
/// account's ceiling, in the rows that open the range.
///
/// Shared with the sibling suite that writes a limit from the state a read
/// reported (`provisioned_limit_from_observed_state.rs`), which drives the same
/// two operations through this harness rather than a second copy of it.
pub const GRANTED_INCREASE: i32 = 500;

/// One emulator with just this service mounted, beside the engine its state —
/// including the account's Service Quotas ceilings — lives in.
pub fn router_and_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.set_request_authentication(false);
    (router, engine)
}

/// The definition that identifies `category`'s API rate limit.
pub fn definition(category: &str) -> Value {
    json!({ "LimitClass": "API_CATEGORY", "Attributes": { "Category": category } })
}

/// The limit `GetProvisionedLimit` reports for `category`.
pub async fn read_back(router: &MultiServiceRouter, case: &str, category: &str) -> Value {
    let payload = ok(
        router,
        "GetProvisionedLimit",
        &json!({ "LimitDefinition": definition(category) }),
    )
    .await;
    payload
        .get("Limit")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the read must carry a limit: {payload}"))
}

/// The rate a client reconciling a configuration takes from a read: the rate the
/// limit reports as provisioned, "the rate that Amazon Cognito currently
/// enforces for your account".
pub fn rate_in_force(case: &str, limit: &Value) -> i32 {
    let reported = limit
        .get("ProvisionedLimitValue")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: the read must report a rate, got {limit}"));
    i32::try_from(reported)
        .unwrap_or_else(|_| panic!("case {case:?}: {reported} is a modelled rate"))
}

/// Ask for `requested` requests per second on `category`'s limit.
pub async fn provision(
    router: &MultiServiceRouter,
    category: &str,
    requested: i32,
) -> (u16, Value) {
    call(
        router,
        "UpdateProvisionedLimit",
        &json!({
            "LimitDefinition": definition(category),
            "RequestedLimitValue": requested,
        }),
    )
    .await
}

/// The limit as every reader of it renders `category` provisioned at `rate`.
pub fn rendered(category: &cognito_idp::state::ApiCategory, rate: i32) -> Value {
    json!({
        "LimitDefinition": definition(category.name),
        "ProvisionedLimitValue": rate,
        "FreeLimitValue": category.free_rate,
    })
}

/// The limit as every reader of it renders `category` while this account has
/// provisioned NO rate for it: the rate it includes, reported both as the rate
/// included at no additional cost and as the rate in force, because that is the
/// rate Amazon Cognito enforces until the account provisions more.
///
/// Shared with the sibling suites that read a limit in that state, so the
/// rendering has one home in this test crate.
pub fn unprovisioned(category: &cognito_idp::state::ApiCategory) -> Value {
    rendered(category, category.free_rate)
}

/// Record a granted Service Quotas increase raising this account's ceiling for
/// `category` to `ceiling`, and return the ceiling now in force.
///
/// A Service Quotas increase is the only thing that moves this ceiling and is not an
/// operation of this service, so it is applied to the account's own quota state rather
/// than over the wire.
pub fn granted_increase(
    engine: &Arc<engine::InMemoryEngine>,
    category: &cognito_idp::state::ApiCategory,
    ceiling: i32,
) -> i32 {
    let service_state = cognito_idp::state::service_state(&**engine).expect("this service's state");
    let mut guard = service_state.lock();
    guard.raise_api_category_quota_ceiling(category, ceiling);
    guard.api_category_quota_ceiling(category)
}

/// Assert that asking `category` for `requested` is stored and answered as the
/// limit, and that a read reports the same limit afterwards.
pub async fn assert_stored(
    router: &MultiServiceRouter,
    case: &str,
    category: &cognito_idp::state::ApiCategory,
    requested: i32,
) {
    let expected = rendered(category, requested);
    let (status, answered) = provision(router, category.name, requested).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a rate inside the account's range is stored, got {status} with {answered}"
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

/// Assert that asking `category` for `requested` — the rate this account has
/// ALREADY provisioned — is refused as a request that adjusts nothing, and
/// leaves the limit reporting `expected`.
pub async fn assert_refused_as_no_op(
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
        (
            400,
            "InvalidParameterException",
            SAME_AS_PROVISIONED_MESSAGE.to_string()
        ),
        "case {case:?}: asking for the rate the account already provisioned ({requested}) must \
         be refused as no adjustment, got {status} with {payload}"
    );
    let reported = read_back(router, case, category.name).await;
    assert_eq!(
        &reported, expected,
        "case {case:?}: the limit must stand where it stood, got {reported}"
    );
}

#[tokio::test]
async fn the_rate_a_read_reports_is_stored_once_and_every_repeat_of_it_is_refused() {
    // The flow a client converging on a configuration runs: read the limit and
    // send back the rate it reported. Nothing is provisioned yet, so that write
    // is the one that provisions the rate and is stored; every repeat of it asks
    // for the rate the account now holds and is refused, leaving the limit
    // exactly where the read found it. The rows vary the
    // width of the account's range — none, so the rate in force is both bounds
    // at once, and one a granted increase opened — and run every API category
    // this account holds through both, so the rule is asserted over limits with
    // different included rates rather than over one.
    for increase in [0, GRANTED_INCREASE] {
        for category in cognito_idp::state::API_CATEGORIES {
            let (router, engine) = router_and_engine();
            let case = format!(
                "{} re-applied with a ceiling {increase} above its included rate",
                category.name
            );
            if increase > 0 {
                granted_increase(&engine, category, category.free_rate + increase);
            }

            let baseline = read_back(&router, &case, category.name).await;
            let requested = rate_in_force(&case, &baseline);
            assert_eq!(
                baseline,
                unprovisioned(category),
                "case {case:?}: a limit the account has provisioned nothing on is enforced at \
                 the rate it includes, got {baseline}"
            );
            assert_eq!(
                requested, category.free_rate,
                "case {case:?}: the rate such a read reports in force is the rate the limit \
                 includes, got {requested}"
            );

            // The first write of that rate is what provisions it, so it is
            // stored and answers the limit at that rate.
            assert_stored(
                &router,
                &format!("{case} (the first write of the reported rate)"),
                category,
                requested,
            )
            .await;

            for repeat in 1..=REPEATS {
                let case = format!("{case} (re-applied {repeat} of {REPEATS})");
                assert_refused_as_no_op(&router, &case, category, requested, &baseline).await;
            }

            // The control: where the granted increase opened room above the rate
            // in force, the rate ABOVE it is an adjustment and is stored — so
            // the refusals above are about the value repeating the account's own
            // rate rather than about the operation refusing every write. And
            // once it is stored, IT is the rate a repeat is refused on.
            if increase > 0 {
                let raised = requested + 1;
                assert_stored(
                    &router,
                    &format!("{case} (one step above the rate in force)"),
                    category,
                    raised,
                )
                .await;
                assert_refused_as_no_op(
                    &router,
                    &format!("{case} (the raised rate re-applied)"),
                    category,
                    raised,
                    &rendered(category, raised),
                )
                .await;
            }
        }
    }
}

#[tokio::test]
async fn the_rate_a_provisioning_stored_is_refused_when_it_is_sent_back() {
    // The same rule measured against a rate this account really provisioned
    // above the included one: a granted increase opens the range, a rate inside
    // it is stored, and asking for THAT rate again adjusts nothing and is
    // refused while it stays in force.
    for category in cognito_idp::state::API_CATEGORIES {
        let (router, engine) = router_and_engine();
        let ceiling = granted_increase(&engine, category, category.free_rate + GRANTED_INCREASE);
        let stored = (category.free_rate + ceiling) / 2;
        let case = format!("{} provisioned at {stored}", category.name);

        let (status, answered) = provision(&router, category.name, stored).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a rate inside the range that the account has not provisioned is \
             stored, got {status} with {answered}"
        );
        let expected = rendered(category, stored);
        assert_eq!(
            answered.get("Limit"),
            Some(&expected),
            "case {case:?}: the update must answer the limit it stored, got {answered}"
        );

        for repeat in 1..=REPEATS {
            let case = format!("{case} (re-applied {repeat} of {REPEATS})");
            assert_refused_as_no_op(&router, &case, category, stored, &expected).await;
        }

        // The included rate is not the rate this account provisioned, so asking
        // for it is an adjustment back down and is stored — which is what makes
        // the refusals above about a value that really repeats the account's own
        // rather than about every write being refused.
        let case = format!("{} released back to its included rate", category.name);
        assert_stored(&router, &case, category, category.free_rate).await;

        // And once the account holds the included rate, asking for THAT again
        // repeats its own value and is refused too.
        let released = rendered(category, category.free_rate);
        assert_refused_as_no_op(
            &router,
            &format!("{case}, re-applied"),
            category,
            category.free_rate,
            &released,
        )
        .await;
    }
}

#[tokio::test]
async fn every_other_rate_inside_the_range_is_stored() {
    let (router, engine) = router_and_engine();

    // The rows differ along where in the account's range the rate sits: one step
    // above its floor (the rate the limit includes), the midpoint, the account's
    // ceiling, and back down to the floor. Each row asks for a rate the account
    // has not provisioned, and the row after it asks for the rate the row before
    // put in force.
    for category in cognito_idp::state::API_CATEGORIES {
        let ceiling = granted_increase(&engine, category, category.free_rate + GRANTED_INCREASE);
        assert_eq!(
            ceiling,
            category.free_rate + GRANTED_INCREASE,
            "case {:?}: the granted increase must be the ceiling in force, got {ceiling}",
            category.name
        );
        let midpoint = (category.free_rate + ceiling) / 2;

        for (position, requested) in [
            ("one step above the floor", category.free_rate + 1),
            ("the midpoint of the range", midpoint),
            ("the account's ceiling", ceiling),
            ("the floor of the range", category.free_rate),
        ] {
            let case = format!("{} asked for {requested} ({position})", category.name);
            assert_stored(&router, &case, category, requested).await;

            // The rate that was just stored is the account's own value now, and
            // asking for it again adjusts nothing and is refused.
            let expected = rendered(category, requested);
            let case = format!("{case}, re-applied");
            assert_refused_as_no_op(&router, &case, category, requested, &expected).await;
        }
    }
}

#[tokio::test]
async fn a_rate_outside_the_range_is_refused_on_the_bound_it_missed_and_stores_nothing() {
    // The control for the tests above: the rate a repeat is refused on stays in
    // force because the refusal stores nothing, while a rate past the
    // account's ceiling is a quota excess and a rate under the limit's included
    // rate is a bad parameter. The rows run over every limit and over both
    // widths of range, and the over-quota rows include a rate far beyond any
    // ceiling as well as the first rate past it.
    for increase in [0, GRANTED_INCREASE] {
        for category in cognito_idp::state::API_CATEGORIES {
            let (router, engine) = router_and_engine();
            let ceiling = if increase > 0 {
                granted_increase(&engine, category, category.free_rate + increase)
            } else {
                category.free_rate
            };

            // The rate the refusals are measured against: where the increase
            // opened the range, a rate this account really provisioned; where it
            // did not, nothing is provisioned at all and the included rate — the
            // only rate the range holds — is the rate in force.
            let expected = if increase > 0 {
                let requested = category.free_rate + 1;
                let (status, answered) = provision(&router, category.name, requested).await;
                assert_eq!(
                    status, 200,
                    "case {:?}: the rate the refusals are measured against is stored first, \
                     got {status} with {answered}",
                    category.name
                );
                rendered(category, requested)
            } else {
                unprovisioned(category)
            };

            let rows = [
                ("the first rate past the ceiling", ceiling + 1),
                // A rate no account's quota reaches, as a client asking for an
                // absurd rate sends it.
                ("a rate far past the ceiling", 2_000_000_000),
            ];
            for (position, requested) in rows {
                let case = format!(
                    "{} asked for {requested} ({position}, ceiling {ceiling})",
                    category.name
                );
                let (status, payload) = provision(&router, category.name, requested).await;
                assert_eq!(
                    (
                        status,
                        error_code(&payload),
                        error_message(&payload).to_string()
                    ),
                    (
                        400,
                        "ServiceQuotaExceededException",
                        above_ceiling_message(i64::from(requested), i64::from(ceiling))
                    ),
                    "case {case:?}: a rate past the ceiling needs a quota increase, got \
                     {status} with {payload}"
                );
                let reported = read_back(&router, &case, category.name).await;
                assert_eq!(
                    reported, expected,
                    "case {case:?}: a refused update must store nothing, got {reported}"
                );
            }

            let requested = category.free_rate - 1;
            let case = format!(
                "{} asked for {requested} (one step below the included rate)",
                category.name
            );
            let (status, payload) = provision(&router, category.name, requested).await;
            assert_eq!(
                (
                    status,
                    error_code(&payload),
                    error_message(&payload).to_string()
                ),
                (
                    400,
                    "InvalidParameterException",
                    below_included_message(i64::from(requested), i64::from(category.free_rate))
                ),
                "case {case:?}: a rate below the included rate is a bad parameter, got {status} \
                 with {payload}"
            );
            let reported = read_back(&router, &case, category.name).await;
            assert_eq!(
                reported, expected,
                "case {case:?}: a refused update must store nothing, got {reported}"
            );
        }
    }
}
