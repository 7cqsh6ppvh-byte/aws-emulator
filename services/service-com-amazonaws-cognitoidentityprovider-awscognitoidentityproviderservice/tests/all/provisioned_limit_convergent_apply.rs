// SPDX-License-Identifier: CC0-1.0

//! A convergent apply of an account's provisioned API rate limit followed by an
//! out-of-range one, driven through the router exactly as an SDK drives it
//! (`POST /` with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: `UpdateProvisionedLimit` "sets the provisioned limit for
//! a specific API category. The value must be between the default limit and your
//! account-level maximum limit in Service Quotas" (this service's model), so
//! every rate inside the account's range for the identified limit is stored and
//! answered as the limit's `ProvisionedLimitValue` — the rate the limit is
//! already enforced at included, whether an adjustment put it there or the
//! category includes it — and a rate above the account's Service Quotas ceiling
//! is the quota refusal, which stores nothing.
//!
//! What this suite adds to the ones beside it is the SEQUENCE a client runs: it
//! reads the limit, writes back exactly the rate the read reported (the apply
//! every reconciler, IaC provider and console apply makes, whether or not the
//! value differs), and only then asks for a rate past the account's ceiling —
//! so the quota refusal is asserted on an account whose rate in force a
//! convergent write just confirmed, and the limit is read again afterwards to
//! show that refusal moved nothing.
//!
//! The rows span what the rule generalises over: the limit (every API category
//! this account holds, whose included rates differ), the width of the account's
//! range (none, so the rate in force is both bounds at once, and one a granted
//! Service Quotas increase opened), where the rate the apply converges on sits
//! in that range (the rate in force, and a rate strictly inside it), how many
//! times the apply is repeated, and how far past the ceiling the refused rate
//! reaches (the first rate past it, and one no account's quota reaches).
//!
//! The harness — the router that holds the account's quota state, the two calls,
//! the rendering of a limit and the granted increase — is the one
//! `provisioned_limit_reapply.rs` already builds for these operations, and the
//! refusal sentence is the one `provisioned_limits.rs` words, both reached
//! through the test crate root rather than copied.

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::log_delivery_configuration::{error_code, error_message};
use super::provisioned_limit_reapply::{
    granted_increase, provision, rate_in_force, read_back, rendered, router_and_engine,
    FAR_PAST_ANY_CEILING, GRANTED_INCREASE,
};
use super::provisioned_limits::above_ceiling_message;

/// How many times the apply is repeated: more than twice, so the answer is
/// asserted beyond the first repeat.
const APPLIES: usize = 3;

#[tokio::test]
async fn an_apply_of_the_rate_a_read_reported_converges_and_the_quota_refusal_is_reachable_after_it()
{
    for increase in [0, GRANTED_INCREASE] {
        for category in cognito_idp::state::API_CATEGORIES {
            let (router, engine) = router_and_engine();
            let ceiling = if increase > 0 {
                granted_increase(&engine, category, category.free_rate + increase)
            } else {
                category.free_rate
            };

            // The rates an apply converges on: the rate the read reports in
            // force (whatever it is), and — where the increase opened room —
            // a rate strictly inside the range as well, applied after it.
            let mut targets: Vec<(&str, Option<i32>)> = vec![("the rate the read reported", None)];
            if increase > 0 {
                targets.push((
                    "a rate strictly inside the range",
                    Some((category.free_rate + ceiling) / 2),
                ));
            }

            let mut in_force = category.free_rate;
            for (position, target) in targets {
                let case = format!(
                    "{} converging on {position} (ceiling {ceiling})",
                    category.name
                );

                // The read a client takes its desired rate from.
                let baseline = read_back(&router, &case, category.name).await;
                let reported = rate_in_force(&case, &baseline);
                assert_eq!(
                    reported, in_force,
                    "case {case:?}: the limit must report the rate in force, got {baseline}"
                );
                assert_eq!(
                    baseline,
                    rendered(category, in_force),
                    "case {case:?}: the read must render the limit at that rate, got {baseline}"
                );

                // The apply itself, repeated: a rate inside the range is stored
                // and echoed every time, so the second apply of a configuration
                // answers what the first one did.
                let requested = target.unwrap_or(reported);
                for apply in 1..=APPLIES {
                    let case = format!("{case} (apply {apply} of {APPLIES}, rate {requested})");
                    let (status, answered) = provision(&router, category.name, requested).await;
                    assert_eq!(
                        (status, answered.get("Limit")),
                        (200, Some(&rendered(category, requested))),
                        "case {case:?}: an apply of a rate inside the account's range must \
                         answer the limit at that rate, got {status} with {answered}"
                    );
                    let after = read_back(&router, &case, category.name).await;
                    assert_eq!(
                        after,
                        rendered(category, requested),
                        "case {case:?}: the read must render the applied rate, got {after}"
                    );
                }
                in_force = requested;

                // And now the rate the apply left in force is what the quota
                // refusal has to leave alone. The rows differ along how far
                // past the account's ceiling the request reaches.
                for (reach, refused) in [
                    ("the first rate past the ceiling", ceiling + 1),
                    ("a rate no account's quota reaches", FAR_PAST_ANY_CEILING),
                ] {
                    let case = format!("{case}, then asked for {refused} ({reach})");
                    let (status, payload) = provision(&router, category.name, refused).await;
                    assert_eq!(
                        (
                            status,
                            error_code(&payload),
                            error_message(&payload).to_string()
                        ),
                        (
                            400,
                            "ServiceQuotaExceededException",
                            above_ceiling_message(i64::from(refused), i64::from(ceiling))
                        ),
                        "case {case:?}: a rate past the account's ceiling needs a quota \
                         increase, got {status} with {payload}"
                    );
                    let after = read_back(&router, &case, category.name).await;
                    assert_eq!(
                        after,
                        rendered(category, in_force),
                        "case {case:?}: the refusal must leave the limit at {in_force}, got \
                         {after}"
                    );
                }
            }
        }
    }
}
