// SPDX-License-Identifier: CC0-1.0

//! The FIRST write of an account's provisioned API rate limit, driven through
//! the router exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: `UpdateProvisionedLimit` "sets the provisioned limit for
//! a specific API category. The value must be between the default limit and your
//! account-level maximum limit in Service Quotas" (this service's model), so
//! every rate from the limit's default rate — the one it reports as
//! `FreeLimitValue`, "the rate included at no additional cost" — up to the
//! account's Service Quotas ceiling is stored and answered as the limit's
//! `ProvisionedLimitValue`. The only no-op the operation refuses is a request
//! for a rate the account has ALREADY PROVISIONED for that limit, the current
//! provisioned limit; a limit the account has provisioned nothing on holds no
//! such rate and reports none — the rate in force there is the default rate,
//! because that is what Amazon Cognito enforces until the account provisions
//! more — so its first write is stored whatever rate in the range it asks for,
//! the default rate included. That makes the rate a read of the limit leaves in
//! force a writable value, which is what an apply of observed configuration
//! sends. Above the account's ceiling the refusal is the quota one, and it
//! stores nothing.
//!
//! The rows span what the rule generalises over: the limit (every API category
//! this account holds, whose default rates differ), where the first write lands
//! in the account's range (its floor — the default rate — one step above it, the
//! midpoint and the account's ceiling), and the width of the range (one a
//! granted Service Quotas increase opened, and the account's own, where the
//! default rate is the only rate the range holds). Every row writes, reads the
//! limit back, repeats the write and reads again.
//!
//! The harness — the router that holds the account's quota state, the two calls,
//! the rendering of a limit and the granted increase — is the one
//! `provisioned_limit_reapply.rs` already builds for these operations, and the
//! refusal sentences are the ones `provisioned_limits.rs` words, both reached
//! through the test crate root rather than copied.

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    assert_stored, granted_increase, provision, rate_in_force, read_back, rendered,
    router_and_engine, unprovisioned, FAR_PAST_ANY_CEILING, GRANTED_INCREASE,
};
use super::provisioned_limits::{above_ceiling_message, already_in_force_message};

#[tokio::test]
async fn the_first_write_of_any_rate_in_the_range_is_stored_and_the_repeat_is_refused() {
    for category in cognito_idp::state::API_CATEGORIES {
        // A granted Service Quotas increase — the only thing that moves the
        // account's ceiling — opens the range, so that positions strictly inside
        // it exist for every limit.
        let ceiling = category.free_rate + GRANTED_INCREASE;
        let rows = [
            ("the floor of the range (the default rate)", category.free_rate),
            ("one step above the floor", category.free_rate + 1),
            ("the midpoint of the range", (category.free_rate + ceiling) / 2),
            ("the account's ceiling", ceiling),
        ];

        for (position, requested) in rows {
            // One account per cell, so each row's write really is the first one
            // this account makes for the limit.
            let (router, engine) = router_and_engine();
            let case = format!(
                "{} asked for {requested} ({position}, ceiling {ceiling}) as its first write",
                category.name
            );
            let granted = granted_increase(&engine, category, ceiling);
            assert_eq!(
                granted, ceiling,
                "case {case:?}: the granted increase must be the ceiling in force, got {granted}"
            );

            // The limit before the write: nothing provisioned, so it reports no
            // provisioned rate and the rate the category includes is the one in
            // force.
            let before = read_back(&router, &case, category.name).await;
            assert_eq!(
                before,
                unprovisioned(category),
                "case {case:?}: a limit nothing has provisioned reports no provisioned rate, \
                 got {before}"
            );

            // The first write of a rate in the range is stored and read back.
            assert_stored(&router, &case, category, requested).await;

            // The repeat asks for the rate the account now holds, which adjusts
            // nothing, and leaves the limit exactly where the write put it.
            let (status, payload) = provision(&router, category.name, requested).await;
            assert_eq!(
                (
                    status,
                    error_code(&payload),
                    error_message(&payload).to_string()
                ),
                (400, "InvalidParameterException", already_in_force_message()),
                "case {case:?}: repeating the rate the account provisioned adjusts nothing, got \
                 {status} with {payload}"
            );
            let after = read_back(&router, &case, category.name).await;
            assert_eq!(
                after,
                rendered(category, requested),
                "case {case:?}: a refused update must store nothing, got {after}"
            );
        }
    }
}

#[tokio::test]
async fn an_account_with_no_increase_writes_back_the_rate_its_read_reported() {
    // The narrowest range there is: no increase has been granted, so the
    // account's ceiling is the limit's own default rate and that rate is the
    // only one the range holds — the rate a read reports and the one an apply of
    // observed configuration writes back. It is still a rate the account has
    // provisioned nothing of, so the write is stored; a rate past the ceiling is
    // the quota refusal, and it stores nothing.
    for category in cognito_idp::state::API_CATEGORIES {
        let (router, _engine) = router_and_engine();
        let case = format!("{} on an account with no increase granted", category.name);

        let reported = read_back(&router, &case, category.name).await;
        let observed = rate_in_force(&case, &reported);
        assert_eq!(
            reported,
            unprovisioned(category),
            "case {case:?}: a limit nothing has provisioned reports no provisioned rate, got \
             {reported}"
        );
        assert_eq!(
            observed, category.free_rate,
            "case {case:?}: the rate such a read leaves in force is the one the category \
             includes, got {observed}"
        );

        assert_stored(
            &router,
            &format!("{case} (the reported rate written back)"),
            category,
            observed,
        )
        .await;

        // The rows differ along how far past the account's ceiling the request
        // reaches: the first rate past it, and one no account's quota reaches.
        for (position, requested) in [
            ("the first rate past the ceiling", observed + 1),
            ("far past any ceiling", FAR_PAST_ANY_CEILING),
        ] {
            let case = format!("{} asked for {requested} ({position})", category.name);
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
                    above_ceiling_message(i64::from(requested), i64::from(category.free_rate))
                ),
                "case {case:?}: a rate past the account's ceiling needs a quota increase, got \
                 {status} with {payload}"
            );
            let after = read_back(&router, &case, category.name).await;
            assert_eq!(
                after,
                rendered(category, observed),
                "case {case:?}: a refused update must store nothing, got {after}"
            );
        }

        // And the write the account already made cannot be repeated: that rate
        // is now its provisioned limit.
        let (status, payload) = provision(&router, category.name, observed).await;
        assert_eq!(
            (
                status,
                error_code(&payload),
                error_message(&payload).to_string()
            ),
            (400, "InvalidParameterException", already_in_force_message()),
            "case {case:?}: repeating the rate the account provisioned adjusts nothing, got \
             {status} with {payload}"
        );
    }
}
