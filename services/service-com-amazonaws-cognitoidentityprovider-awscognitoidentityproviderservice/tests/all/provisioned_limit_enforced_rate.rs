// SPDX-License-Identifier: CC0-1.0

//! The rate an account-level limit reports as PROVISIONED, over the wire,
//! driven through the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: `LimitType.ProvisionedLimitValue` is a member every
//! limit carries — it is `@required` with a `@default` (this service's model) —
//! and it reports "the rate that Amazon Cognito currently enforces for your
//! account". Every limit is enforced at some rate, so every answer of either
//! limit operation carries that member: the rate an adjustment stored once the
//! account has provisioned one, and otherwise the rate the limit includes at no
//! additional cost, which is what Amazon Cognito enforces until the account
//! provisions more. So the rate reported is never below the same answer's
//! `FreeLimitValue`, a reader of it needs no second member to learn the rate in
//! force, and the rate an `UpdateProvisionedLimit` answers is the rate the next
//! `GetProvisionedLimit` reports.
//!
//! The rows span what the rule generalises over: WHICH limit (every API category
//! this account holds, whose included rates differ), WHICH state it is read in
//! (nothing provisioned, and a rate provisioned at each position of the
//! account's range), and WHICH operation answers the limit (the read, and the
//! write's own answer). The harness — the router that holds the account's quota
//! state, the two calls, the rendering of a limit and the granted Service Quotas
//! increase — is the one `provisioned_limit_reapply.rs` already builds for these
//! operations, reached through the test crate root rather than copied.

use serde_json::Value;
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::provisioned_limit_reapply::{
    granted_increase, provision, read_back, rendered, router_and_engine, GRANTED_INCREASE,
};

/// The two rates one answer reports: what it enforces, and what the limit
/// includes at no additional cost.
fn reported_rates(case: &str, limit: &Value) -> (i64, i64) {
    let enforced = limit
        .get("ProvisionedLimitValue")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| {
            panic!("case {case:?}: every limit reports the rate it is enforced at, got {limit}")
        });
    let included = limit
        .get("FreeLimitValue")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| {
            panic!("case {case:?}: every limit reports the rate it includes, got {limit}")
        });
    (enforced, included)
}

/// Assert that `limit` reports `expected` as the rate in force beside the rate
/// `category` includes, and that the rate in force is not below it.
fn assert_reports(
    case: &str,
    limit: &Value,
    category: &cognito_idp::state::ApiCategory,
    expected: i32,
) {
    let (enforced, included) = reported_rates(case, limit);
    assert_eq!(
        enforced,
        i64::from(expected),
        "case {case:?}: expected the rate in force {expected}, got {limit}"
    );
    assert_eq!(
        included,
        i64::from(category.free_rate),
        "case {case:?}: expected the included rate {}, got {limit}",
        category.free_rate
    );
    assert!(
        enforced >= included,
        "case {case:?}: the rate in force must not be below the included rate {included}, got \
         {enforced}"
    );
}

#[tokio::test]
async fn every_limit_reports_the_rate_it_is_enforced_at() {
    for category in cognito_idp::state::API_CATEGORIES {
        // A granted Service Quotas increase — the only thing that moves the
        // account's ceiling — opens the range, so rates above the included one
        // can be provisioned at all.
        let ceiling = category.free_rate + GRANTED_INCREASE;
        let adjustments = [
            ("one step above the included rate", category.free_rate + 1),
            ("the midpoint of the range", (category.free_rate + ceiling) / 2),
            ("the account's ceiling", ceiling),
        ];

        for (position, requested) in adjustments {
            // One account per row, so the state before the adjustment really is
            // a limit this account has provisioned nothing on.
            let (router, engine) = router_and_engine();
            let case = format!(
                "{} provisioned at {requested} ({position}, ceiling {ceiling})",
                category.name
            );
            granted_increase(&engine, category, ceiling);

            // Nothing provisioned: the rate in force is the rate the limit
            // includes, reported by the read itself.
            let before = read_back(&router, &case, category.name).await;
            assert_reports(
                &format!("{case} (before the adjustment)"),
                &before,
                category,
                category.free_rate,
            );

            // The write's own answer reports the rate it just put in force …
            let (status, answered) = provision(&router, category.name, requested).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a rate inside the account's range is stored, got {status} with \
                 {answered}"
            );
            let written = answered
                .get("Limit")
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: the update must answer a limit: \
                                           {answered}"));
            assert_reports(
                &format!("{case} (the update's own answer)"),
                &written,
                category,
                requested,
            );

            // … and so does every read after it, with the whole limit rendered
            // the same way by both operations.
            let after = read_back(&router, &case, category.name).await;
            assert_reports(
                &format!("{case} (read back)"),
                &after,
                category,
                requested,
            );
            assert_eq!(
                after,
                rendered(category, requested),
                "case {case:?}: both operations must render one limit, got {after}"
            );
            assert_eq!(
                after, written,
                "case {case:?}: the read must report what the write answered, got {after}"
            );
        }
    }
}

#[tokio::test]
async fn a_fresh_account_reports_the_included_rate_of_every_limit_it_holds() {
    // The state every account starts in, read over the wire: each limit reports
    // the rate it includes as the rate in force, and a second read answers the
    // same limit — nothing about the account moved. The rows are every API
    // category this account holds, whose included rates differ.
    let (router, _engine) = router_and_engine();

    for category in cognito_idp::state::API_CATEGORIES {
        let case = format!("a fresh account's {} limit", category.name);
        let reported = read_back(&router, &case, category.name).await;
        assert_reports(&case, &reported, category, category.free_rate);

        let again = read_back(&router, &format!("{case} (read twice)"), category.name).await;
        assert_eq!(
            again, reported,
            "case {case:?}: reading twice must answer the same limit, got {again}"
        );
    }
}
