// SPDX-License-Identifier: CC0-1.0

//! Writing an account's provisioned API rate limit from the state a read of it
//! reported, driven through the router exactly as an SDK drives it (`POST /`
//! with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: `UpdateProvisionedLimit` "sets the provisioned limit for
//! a specific API category. The value must be between the default limit and your
//! account-level maximum limit in Service Quotas" (this service's model), so a
//! rate inside the account's range for the limit is an accepted write unless the
//! account has ALREADY provisioned it: the rate a read reports is the rate the
//! limit is enforced at, which the account itself asked for only once an
//! adjustment stored it — so writing that value back provisions it where the
//! category merely includes it, and adjusts nothing, and is refused
//! `InvalidParameterException`, where the account's own provisioning put it
//! there. Either way the limit stands exactly where the read found it. The rate
//! beside it is an adjustment and is stored. The
//! refusals are the rates outside the range, among them a rate past
//! the account's Service Quotas ceiling, a quota excess; a refusal stores
//! nothing.
//!
//! The rows vary the limit (every API category this account holds, whose
//! included rates differ) and the state the rate in force comes from (the
//! included rate, with nothing provisioned, and a rate a provisioning stored).
//! The harness — the router, the two calls, the rendering of a limit and the
//! granted increase — is the one `provisioned_limit_reapply.rs` already builds
//! for these operations, and the refusal sentences are the ones
//! `provisioned_limits.rs` words, both reached through the test crate root
//! rather than copied.

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    assert_refused_as_no_op, assert_stored, granted_increase, provision, rate_in_force, read_back,
    router_and_engine, unprovisioned, GRANTED_INCREASE,
};
use super::provisioned_limits::above_ceiling_message;

#[tokio::test]
async fn the_rate_a_read_reports_is_written_back_and_decided_on_who_put_it_in_force() {
    // The apply configuration tooling, retries and reconciliation loops
    // perform: read the limit, then write back exactly the rate the read
    // reported. Where the account provisioned that rate the write adjusts
    // nothing and is refused; where the limit merely includes it the write is
    // what provisions it and is stored. The rows vary the limit and
    // the state the rate in force comes from, so the reported rate is the
    // category's included rate in half of them and a rate the account
    // provisioned in the others.
    for provisioned_first in [false, true] {
        for category in cognito_idp::state::API_CATEGORIES {
            let (router, engine) = router_and_engine();
            let state = if provisioned_first {
                "after a provisioning stored a rate"
            } else {
                "with nothing provisioned"
            };
            let case = format!("{} {state}", category.name);
            // A granted increase opens the range above the included rate, which
            // is what gives every row a rate the limit does not hold.
            let ceiling = granted_increase(
                &engine,
                category,
                category.free_rate + GRANTED_INCREASE,
            );
            if provisioned_first {
                assert_stored(
                    &router,
                    &format!("{case} (standing set up)"),
                    category,
                    (category.free_rate + ceiling) / 2,
                )
                .await;
            }

            let reported = read_back(&router, &case, category.name).await;
            let observed = rate_in_force(&case, &reported);
            if !provisioned_first {
                assert_eq!(
                    reported,
                    unprovisioned(category),
                    "case {case:?}: a limit nothing has provisioned is enforced at the rate it \
                     includes, got {reported}"
                );
                assert_eq!(
                    observed, category.free_rate,
                    "case {case:?}: the rate such a read reports in force is the one the \
                     category includes, got {observed}"
                );
            }

            // The write the issue is about: the rate the read reported goes back
            // in, decided on whether the ACCOUNT had provisioned it.
            if provisioned_first {
                assert_refused_as_no_op(&router, &case, category, observed, &reported).await;
            } else {
                assert_stored(&router, &case, category, observed).await;
            }

            // The control: the rate beside it is an adjustment, and comes back
            // in the required `Limit` structure and out of the next read.
            assert_stored(
                &router,
                &format!("{case} (one step above the rate in force)"),
                category,
                observed + 1,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn a_rate_past_the_ceiling_is_the_refusal_this_operation_makes_and_stores_nothing() {
    // The second control: a write inside the range is accepted, and the refusal
    // this operation makes is about the account's quota. The rows run over every
    // limit, with the ceiling the account's own default (no increase granted) so
    // the rate past it is the first rate above the one in force.
    for category in cognito_idp::state::API_CATEGORIES {
        let (router, _engine) = router_and_engine();
        let case = format!("{} on a fresh account", category.name);

        let reported = read_back(&router, &case, category.name).await;
        let observed = rate_in_force(&case, &reported);
        assert_eq!(
            observed, category.free_rate,
            "case {case:?}: the rate a fresh limit leaves in force is the one it includes, got \
             {observed}"
        );

        // A rate past the account's ceiling needs a quota increase, whatever the
        // limit reports in force. The rows differ along how far past it reaches.
        for (position, requested) in [
            ("the first rate past the ceiling", category.free_rate + 1),
            ("a rate far past the ceiling", 2_000_000_000),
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
                "case {case:?}: a rate past the ceiling is a quota excess, got {status} \
                 with {payload}"
            );
            let after = read_back(&router, &case, category.name).await;
            assert_eq!(
                after,
                unprovisioned(category),
                "case {case:?}: a refused update must store nothing, got {after}"
            );
        }
    }
}
